//! Traduzione dello stato di Soloist in [`PlayerEvent`].
//!
//! Soloist è un dispositivo Spotify Connect: lo stato può cambiare anche dal
//! telefono, quindi si parte sempre da ciò che comunica, non dai comandi inviati.

use std::time::{Duration, Instant};

use player_core::{EndReason, ListenTracker, PlayerEvent, QueueItem, Repeat, TrackUri};

use crate::{
    connection::from_percent,
    protocol::{Entity, Event, Options, Position, QueueEntry, Status},
};

/// Soloist non dice perché un brano è finito: se mancava meno di così, era finito
/// da solo, altrimenti è stato saltato.
const END_TOLERANCE: Duration = Duration::from_secs(3);

pub struct State {
    /// Se `false`, lo stato riguarda un altro dispositivo dello stesso account.
    /// `None` finché Soloist non lo comunica.
    active: Option<bool>,
    /// Brano corrente e sua durata (zero se sconosciuta).
    item: Option<(TrackUri, Duration)>,
    status: Status,
    /// Ultimo stato comunicato all'app per il brano corrente.
    shown: Option<Status>,
    position: Anchor,
    listens: ListenTracker,
    /// Ultimi valori comunicati: Soloist li manda a pezzi, l'app li riceve insieme.
    settings: (u16, bool, Repeat),
    upcoming: Vec<QueueItem>,
    context: Option<String>,
}

/// Posizione nota a un certo istante: quella attuale si calcola da qui.
struct Anchor {
    position: Duration,
    at: Instant,
    speed: f64,
}

impl State {
    pub fn new(now: Instant) -> Self {
        Self {
            active: None,
            item: None,
            status: Status::Idle,
            shown: None,
            position: Anchor {
                position: Duration::ZERO,
                at: now,
                speed: 0.0,
            },
            listens: ListenTracker::default(),
            settings: (0, false, Repeat::Off),
            upcoming: vec![],
            context: None,
        }
    }

    /// `unix_ms` è l'ora corrente, nello stesso formato dei messaggi di Soloist.
    pub fn apply(&mut self, event: Event, now: Instant, unix_ms: f64) -> Vec<PlayerEvent> {
        let mut out = vec![];
        match event {
            Event::PlaybackState {
                status,
                item,
                context,
                position,
                volume,
                options,
                is_active,
            } => {
                self.set_active(is_active, &mut out);
                let (old_volume, ..) = self.settings;
                self.set_settings(volume.map_or(old_volume, from_percent), options, &mut out);
                self.set_context(context, &mut out);
                self.set_item(item, now, &mut out);
                if let Some(position) = position {
                    self.set_position(&position, now, unix_ms, &mut out);
                }
                self.set_status(status, now, &mut out);
                self.tick(now, &mut out);
            }
            Event::TrackChanged { item } => {
                self.set_item(item, now, &mut out);
                self.set_status(self.status, now, &mut out);
            }
            Event::PlaybackChanged { status } => self.set_status(status, now, &mut out),
            Event::PositionSync { position } => {
                self.set_position(&position, now, unix_ms, &mut out);
                self.set_status(self.status, now, &mut out);
                if self.item.is_some() {
                    out.push(self.position_event(now));
                }
            }
            Event::Error { message } => out.push(PlayerEvent::Error {
                track: None,
                message: format!("Soloist: {message}"),
            }),
            Event::VolumeChanged { volume } => {
                self.set_settings(from_percent(volume), None, &mut out);
            }
            Event::OptionsChanged { options } => {
                let (volume, ..) = self.settings;
                self.set_settings(volume, Some(options), &mut out);
            }
            Event::ContextChanged { context } => self.set_context(context, &mut out),
            Event::QueueChanged { upcoming } => {
                self.upcoming = upcoming.into_iter().filter_map(queue_item).collect();
                out.push(self.queue_event());
            }
            Event::AuthState { is_active, .. } | Event::DeviceChanged { is_active } => {
                self.set_active(is_active, &mut out);
            }
            Event::Other => {}
        }
        out
    }

    /// Posizione periodica: Soloist comunica solo i cambiamenti.
    pub fn tick(&self, now: Instant, out: &mut Vec<PlayerEvent>) {
        if self.is_playing() && self.item.is_some() {
            out.push(self.position_event(now));
        }
    }

    /// Dimentica il brano corrente.
    pub fn close(&mut self, reason: EndReason, now: Instant) -> Vec<PlayerEvent> {
        self.item = None;
        self.shown = None;
        self.listens.end(reason, now).into_iter().collect()
    }

    pub fn is_active(&self) -> bool {
        self.active == Some(true)
    }

    fn set_active(&mut self, active: bool, out: &mut Vec<PlayerEvent>) {
        if self.active != Some(active) {
            self.active = Some(active);
            out.push(PlayerEvent::Device { here: active });
        }
    }

    pub fn is_playing(&self) -> bool {
        self.status == Status::Playing
    }

    /// Suona qualcosa di cui non conosciamo il brano.
    pub fn is_playing_unknown(&self) -> bool {
        self.is_playing() && self.item.is_none()
    }

    pub fn listening_to(&self, track: &TrackUri) -> bool {
        self.listens.track() == Some(track)
    }

    fn set_settings(&mut self, volume: u16, options: Option<Options>, out: &mut Vec<PlayerEvent>) {
        let (_, shuffle, repeat) = self.settings;
        let (shuffle, repeat) = match options {
            Some(options) => (
                options.shuffle,
                match &*options.repeat {
                    "context" => Repeat::Context,
                    "track" => Repeat::Track,
                    _ => Repeat::Off,
                },
            ),
            None => (shuffle, repeat),
        };
        if self.settings != (volume, shuffle, repeat) {
            self.settings = (volume, shuffle, repeat);
            out.push(PlayerEvent::Settings {
                volume,
                shuffle,
                repeat,
            });
        }
    }

    fn set_context(&mut self, context: Option<Entity>, out: &mut Vec<PlayerEvent>) {
        let context = context
            .map(|entity| entity.uri)
            .filter(|uri| !uri.is_empty());
        if self.context != context {
            self.context = context;
            out.push(self.queue_event());
        }
    }

    fn queue_event(&self) -> PlayerEvent {
        PlayerEvent::Queue {
            upcoming: self.upcoming.clone(),
            context: self.context.clone(),
        }
    }

    fn set_item(&mut self, entity: Option<Entity>, now: Instant, out: &mut Vec<PlayerEvent>) {
        // Podcast e pubblicità non sono brani: per l'app equivale a nessun brano.
        let item = entity.and_then(|entity| {
            let track = entity.uri.parse().ok()?;
            Some((track, millis(entity.decorations.playback.duration_ms)))
        });
        let uri = |item: &Option<(TrackUri, Duration)>| item.as_ref().map(|(uri, _)| uri.clone());
        if uri(&self.item) != uri(&item) {
            let reason = self.end_reason(EndReason::Skipped, now);
            out.extend(self.listens.end(reason, now));
            self.shown = None;
            self.position = Anchor {
                position: Duration::ZERO,
                at: now,
                speed: 1.0,
            };
        }
        self.item = item;
    }

    fn set_position(
        &mut self,
        position: &Position,
        now: Instant,
        unix_ms: f64,
        out: &mut Vec<PlayerEvent>,
    ) {
        // Con la ripetizione attiva il brano ricomincia senza `track_changed`: dalla
        // fine all'inizio è un nuovo ascolto.
        if position.position_ms < 1000.0
            && self.end_reason(EndReason::Skipped, now) == EndReason::Finished
        {
            out.extend(self.listens.end(EndReason::Finished, now));
        }
        let age_ms = (unix_ms - position.timestamp_ms).max(0.0);
        self.position = Anchor {
            position: millis(position.position_ms + age_ms * position.speed),
            at: now,
            speed: position.speed,
        };
    }

    fn set_status(&mut self, status: Status, now: Instant, out: &mut Vec<PlayerEvent>) {
        if status != Status::Playing {
            // Blocca la posizione: il messaggio che la aggiorna può arrivare dopo.
            self.position = Anchor {
                position: self.position_at(now),
                at: now,
                speed: 0.0,
            };
        } else if !self.is_playing() {
            self.position.at = now;
            self.position.speed = 1.0;
        }
        self.status = status;

        let Some((track, duration)) = self.item.clone() else {
            return;
        };
        match status {
            Status::Playing if self.listens.track().is_none() => {
                out.push(self.listens.start(track, duration, now));
            }
            Status::Playing if self.shown != Some(Status::Playing) => {
                self.listens.resume(now);
                out.push(PlayerEvent::Resumed {
                    position: self.position_at(now),
                });
            }
            Status::Paused if self.shown != Some(Status::Paused) => {
                self.listens.pause(now);
                out.push(PlayerEvent::Paused {
                    position: self.position_at(now),
                });
            }
            Status::Buffering => self.listens.pause(now),
            Status::Idle => {
                let reason = self.end_reason(EndReason::Stopped, now);
                out.extend(self.listens.end(reason, now));
            }
            _ => {}
        }
        self.shown = Some(status);
    }

    fn end_reason(&self, otherwise: EndReason, now: Instant) -> EndReason {
        match &self.item {
            Some((_, duration))
                if !duration.is_zero() && self.position_at(now) + END_TOLERANCE >= *duration =>
            {
                EndReason::Finished
            }
            _ => otherwise,
        }
    }

    fn position_event(&self, now: Instant) -> PlayerEvent {
        PlayerEvent::Position {
            position: self.position_at(now),
        }
    }

    fn position_at(&self, now: Instant) -> Duration {
        let elapsed_ms = (now - self.position.at).as_secs_f64() * 1000.0;
        let position = self.position.position + millis(elapsed_ms * self.position.speed);
        match &self.item {
            Some((_, duration)) if !duration.is_zero() => position.min(*duration),
            _ => position,
        }
    }
}

/// Solo i brani: podcast e pubblicità non si possono mostrare come tali.
fn queue_item(entry: QueueEntry) -> Option<QueueItem> {
    let item = entry.item;
    let names: Vec<_> = item
        .decorations
        .creators
        .into_iter()
        .map(|creator| creator.entity.decorations.identity.name)
        .collect();
    let covers = item.decorations.visual_identity.cover;
    // La più piccola basta per le righe della coda.
    let cover = covers
        .iter()
        .find(|cover| cover.size == "small")
        .or(covers.first())
        .map(|cover| cover.url.clone());
    Some(QueueItem {
        track: item.uri.parse().ok()?,
        title: item.decorations.identity.name,
        artist: names.join(", "),
        cover,
        queued: entry.source == "queue",
    })
}

/// I valori negativi diventano zero.
fn millis(ms: f64) -> Duration {
    Duration::from_millis(ms as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "spotify:track:4uLU6hMCjMI75M1A2tKUQC";
    const B: &str = "spotify:track:2JRo0gjbX4GrCqBYdRohoo";

    struct Harness {
        state: State,
        start: Instant,
    }

    impl Harness {
        fn new() -> Self {
            let start = Instant::now();
            Self {
                state: State::new(start),
                start,
            }
        }

        /// Applica un messaggio JSON come lo invierebbe Soloist dopo `secs` secondi.
        fn at(&mut self, secs: u64, json: &str) -> Vec<PlayerEvent> {
            let event = serde_json::from_str(json).unwrap();
            let now = self.start + Duration::from_secs(secs);
            self.state.apply(event, now, secs as f64 * 1000.0)
        }
    }

    fn track_changed(uri: &str) -> String {
        format!(
            r#"{{"type":"track_changed","item":{{"uri":"{uri}","entity_type":"track",
            "decorations":{{"identity":{{"name":"x"}},
            "playback":{{"duration_ms":200000,"content_ratings":[]}}}}}}}}"#
        )
    }

    fn status(status: &str) -> String {
        format!(r#"{{"type":"playback_changed","status":"{status}"}}"#)
    }

    fn ended(events: &[PlayerEvent]) -> Option<(u64, EndReason)> {
        events.iter().find_map(|event| match event {
            PlayerEvent::TrackEnded {
                listened, reason, ..
            } => Some((listened.as_secs(), *reason)),
            _ => None,
        })
    }

    #[test]
    fn starts_whatever_the_message_order() {
        for order in [[0, 1], [1, 0]] {
            let messages = [track_changed(A), status("playing")];
            let mut h = Harness::new();
            let events: Vec<_> = order.iter().flat_map(|&i| h.at(0, &messages[i])).collect();
            assert!(
                matches!(&events[..], [PlayerEvent::TrackStarted { track, duration, .. }]
                    if track.as_str() == A && duration.as_secs() == 200),
                "{events:?}"
            );
        }
    }

    #[test]
    fn next_track_at_the_end_is_finished() {
        let mut h = Harness::new();
        h.at(0, &track_changed(A));
        h.at(0, &status("playing"));
        let events = h.at(199, &track_changed(B));
        assert_eq!(ended(&events), Some((199, EndReason::Finished)));
        assert!(matches!(events[1], PlayerEvent::TrackStarted { .. }));
    }

    #[test]
    fn next_track_midway_is_a_skip_and_pauses_do_not_count() {
        let mut h = Harness::new();
        h.at(0, &track_changed(A));
        h.at(0, &status("playing"));
        assert!(matches!(
            h.at(20, &status("paused"))[..],
            [PlayerEvent::Paused { position }] if position.as_secs() == 20
        ));
        assert!(matches!(
            h.at(500, &status("playing"))[..],
            [PlayerEvent::Resumed { position }] if position.as_secs() == 20
        ));
        let events = h.at(510, &track_changed(B));
        assert_eq!(ended(&events), Some((30, EndReason::Skipped)));
    }

    #[test]
    fn stale_position_is_brought_up_to_date() {
        let mut h = Harness::new();
        h.at(0, &track_changed(A));
        h.at(0, &status("playing"));
        let sync = r#"{"type":"position_sync",
            "position":{"position_ms":40000,"timestamp_ms":45000,"speed":1.0}}"#;
        assert!(matches!(
            h.at(50, sync)[..],
            [PlayerEvent::Position { position }] if position.as_secs() == 45
        ));
    }

    /// Sequenza registrata da Soloist 2.0.0 con la ripetizione attiva.
    #[test]
    fn a_repeated_track_is_a_new_listen() {
        let mut h = Harness::new();
        h.at(0, &track_changed(A));
        h.at(0, &status("playing"));
        h.at(200, &status("buffering"));
        let restart = r#"{"type":"position_sync",
            "position":{"position_ms":0,"timestamp_ms":200000,"speed":0}}"#;
        assert_eq!(ended(&h.at(200, restart)), Some((200, EndReason::Finished)));
        assert!(matches!(
            h.at(201, &status("playing"))[..],
            [PlayerEvent::TrackStarted { .. }]
        ));
        assert_eq!(
            ended(&h.at(211, &track_changed(B))),
            Some((10, EndReason::Skipped))
        );
    }

    #[test]
    fn idle_ends_the_listen() {
        let mut h = Harness::new();
        h.at(0, &track_changed(A));
        h.at(0, &status("playing"));
        assert_eq!(
            ended(&h.at(50, &status("idle"))),
            Some((50, EndReason::Stopped))
        );
    }

    #[test]
    fn unknown_messages_and_podcasts_are_ignored() {
        let mut h = Harness::new();
        assert!(h.at(0, r#"{"type":"future","x":1}"#).is_empty());
        assert!(h.at(0, &track_changed("spotify:episode:x")).is_empty());
        assert!(h.at(0, &status("playing")).is_empty());
        assert!(h.state.is_playing_unknown());
    }

    #[test]
    fn settings_arrive_together() {
        let mut h = Harness::new();
        let events = h.at(0, r#"{"type":"volume_changed","volume":100}"#);
        assert_eq!(
            events,
            [PlayerEvent::Settings {
                volume: u16::MAX,
                shuffle: false,
                repeat: Repeat::Off
            }]
        );
        let options = r#"{"type":"options_changed","options":{"shuffle":true,"repeat":"track"}}"#;
        assert!(matches!(
            &h.at(1, options)[..],
            [PlayerEvent::Settings {
                volume: u16::MAX,
                shuffle: true,
                repeat: Repeat::Track
            }]
        ));
        assert!(h.at(2, options).is_empty());
    }

    #[test]
    fn device_changes_are_reported_once() {
        let mut h = Harness::new();
        let elsewhere = r#"{"type":"device_changed","is_active":false}"#;
        assert_eq!(h.at(0, elsewhere), [PlayerEvent::Device { here: false }]);
        assert!(h.at(1, elsewhere).is_empty());
        assert_eq!(
            h.at(2, r#"{"type":"device_changed","is_active":true}"#),
            [PlayerEvent::Device { here: true }]
        );
    }

    #[test]
    fn queue_keeps_only_tracks_with_their_details() {
        let mut h = Harness::new();
        let entry = |uri: &str, source: &str| {
            format!(
                r#"{{"uid":"u","source":"{source}","item":{{"uri":"{uri}","decorations":{{
                "identity":{{"name":"Titolo"}},
                "visual_identity":{{"cover":[{{"url":"grande","size":"large"}},{{"url":"piccola","size":"small"}}]}},
                "creators":[{{"entity":{{"uri":"a","decorations":{{"identity":{{"name":"A"}}}}}}}},
                            {{"entity":{{"uri":"b","decorations":{{"identity":{{"name":"B"}}}}}}}}]}}}}}}"#
            )
        };
        let message = format!(
            r#"{{"type":"queue_changed","previous":[],"upcoming":[{},{}]}}"#,
            entry(A, "queue"),
            entry("spotify:episode:x", "context")
        );
        let events = h.at(0, &message);
        let [
            PlayerEvent::Queue {
                upcoming,
                context: None,
            },
        ] = &events[..]
        else {
            panic!("{events:?}");
        };
        assert_eq!(upcoming.len(), 1);
        let item = &upcoming[0];
        assert_eq!(item.track.as_str(), A);
        assert_eq!((&*item.title, &*item.artist), ("Titolo", "A, B"));
        assert_eq!(item.cover.as_deref(), Some("piccola"));
        assert!(item.queued);
        let context = r#"{"type":"context_changed","context":{"uri":"spotify:playlist:p"}}"#;
        assert!(matches!(
            &h.at(1, context)[..],
            [PlayerEvent::Queue { context: Some(uri), .. }] if uri == "spotify:playlist:p"
        ));
    }
}
