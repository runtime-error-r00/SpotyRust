//! Traduzione degli eventi di librespot in [`PlayerEvent`].

use std::time::{Duration, Instant, SystemTime};

use librespot_core::SpotifyUri;
use librespot_playback::player::{PlayerEvent as EngineEvent, PlayerEventChannel};
use player_core::{EndReason, EventSender, PlayerEvent, TrackUri};

/// librespot segnala la fine allo stesso modo anche quando un errore interrompe il
/// brano: se manca più di così, non è arrivato in fondo.
const END_TOLERANCE: Duration = Duration::from_secs(10);

pub(crate) async fn forward(mut engine: PlayerEventChannel, events: EventSender) {
    let mut translator = Translator::default();
    while let Some(event) = engine.recv().await {
        for event in translator.translate(event, Instant::now()) {
            if events.send(event).is_err() {
                return;
            }
        }
    }
    // Il thread di librespot è terminato: se l'app è in chiusura nessuno ascolta più.
    for event in translator.engine_stopped(Instant::now()) {
        let _ = events.send(event);
    }
}

/// Un ascolto in corso, dall'avvio del brano alla sua fine.
struct Listen {
    track: TrackUri,
    started_at: SystemTime,
    /// Tempo accumulato fino all'ultima pausa.
    listened: Duration,
    /// Da quando suona senza interruzioni; `None` in pausa.
    playing_since: Option<Instant>,
}

#[derive(Default)]
struct Translator {
    current: Option<Listen>,
    /// Durata e posizione dell'ultimo brano caricato.
    duration: Duration,
    position: Duration,
}

impl Translator {
    fn translate(&mut self, event: EngineEvent, now: Instant) -> Vec<PlayerEvent> {
        match event {
            // Ogni caricamento ha un nuovo ID: l'ascolto precedente è stato saltato.
            EngineEvent::PlayRequestIdChanged { .. } => self.end(EndReason::Skipped, now),
            EngineEvent::TrackChanged { audio_item } => {
                self.duration = Duration::from_millis(audio_item.duration_ms.into());
                vec![]
            }
            EngineEvent::Playing {
                track_id,
                position_ms,
                ..
            } => self.playing(&track_id, position_ms, now),
            EngineEvent::Paused { position_ms, .. } => {
                let position = self.moved_to(position_ms);
                if let Some(listen) = &mut self.current {
                    listen.stop_clock(now);
                }
                vec![PlayerEvent::Paused { position }]
            }
            EngineEvent::PositionChanged { position_ms, .. }
            | EngineEvent::PositionCorrection { position_ms, .. }
            | EngineEvent::Seeked { position_ms, .. } => vec![PlayerEvent::Position {
                position: self.moved_to(position_ms),
            }],
            EngineEvent::EndOfTrack { .. } => {
                if self.position + END_TOLERANCE >= self.duration {
                    self.end(EndReason::Finished, now)
                } else {
                    self.fail("Riproduzione interrotta da un errore", now)
                }
            }
            EngineEvent::Stopped { .. } => self.end(EndReason::Stopped, now),
            EngineEvent::Unavailable { track_id, .. } => vec![PlayerEvent::Error {
                track: to_track_uri(&track_id),
                message: "Brano non disponibile".to_owned(),
            }],
            _ => vec![],
        }
    }

    fn engine_stopped(&mut self, now: Instant) -> Vec<PlayerEvent> {
        self.fail(
            "Il motore audio si è fermato: controlla che ci sia un dispositivo audio",
            now,
        )
    }

    fn playing(&mut self, track: &SpotifyUri, position_ms: u32, now: Instant) -> Vec<PlayerEvent> {
        let position = self.moved_to(position_ms);
        if let Some(listen) = &mut self.current {
            listen.playing_since.get_or_insert(now);
            return vec![PlayerEvent::Resumed { position }];
        }
        let Some(track) = to_track_uri(track) else {
            return vec![];
        };
        let started_at = SystemTime::now();
        self.current = Some(Listen {
            track: track.clone(),
            started_at,
            listened: Duration::ZERO,
            playing_since: Some(now),
        });
        vec![
            PlayerEvent::TrackStarted {
                track,
                started_at,
                duration: self.duration,
            },
            PlayerEvent::Position { position },
        ]
    }

    fn moved_to(&mut self, position_ms: u32) -> Duration {
        self.position = Duration::from_millis(position_ms.into());
        self.position
    }

    /// Chiude l'ascolto in corso; niente se era già chiuso.
    fn end(&mut self, reason: EndReason, now: Instant) -> Vec<PlayerEvent> {
        let Some(mut listen) = self.current.take() else {
            return vec![];
        };
        listen.stop_clock(now);
        vec![PlayerEvent::TrackEnded {
            track: listen.track,
            started_at: listen.started_at,
            listened: listen.listened,
            reason,
        }]
    }

    fn fail(&mut self, message: &str, now: Instant) -> Vec<PlayerEvent> {
        let track = self.current.as_ref().map(|listen| listen.track.clone());
        let mut events = self.end(EndReason::Failed, now);
        events.push(PlayerEvent::Error {
            track,
            message: message.to_owned(),
        });
        events
    }
}

impl Listen {
    fn stop_clock(&mut self, now: Instant) {
        if let Some(since) = self.playing_since.take() {
            self.listened += now - since;
        }
    }
}

fn to_track_uri(uri: &SpotifyUri) -> Option<TrackUri> {
    uri.to_uri().ok()?.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    const URI: &str = "spotify:track:4uLU6hMCjMI75M1A2tKUQC";

    struct Harness {
        translator: Translator,
        start: Instant,
    }

    impl Harness {
        /// Un brano di 200 secondi appena caricato.
        fn new() -> Self {
            Self {
                translator: Translator {
                    duration: Duration::from_secs(200),
                    ..Translator::default()
                },
                start: Instant::now(),
            }
        }

        fn at(&mut self, secs: u64, event: EngineEvent) -> Vec<PlayerEvent> {
            self.translator
                .translate(event, self.start + Duration::from_secs(secs))
        }
    }

    fn uri() -> SpotifyUri {
        SpotifyUri::from_uri(URI).unwrap()
    }

    fn playing(position_ms: u32) -> EngineEvent {
        EngineEvent::Playing {
            play_request_id: 1,
            track_id: uri(),
            position_ms,
        }
    }

    fn paused(position_ms: u32) -> EngineEvent {
        EngineEvent::Paused {
            play_request_id: 1,
            track_id: uri(),
            position_ms,
        }
    }

    fn position(position_ms: u32) -> EngineEvent {
        EngineEvent::PositionChanged {
            play_request_id: 1,
            track_id: uri(),
            position_ms,
        }
    }

    fn end_of_track() -> EngineEvent {
        EngineEvent::EndOfTrack {
            play_request_id: 1,
            track_id: uri(),
        }
    }

    fn ended(events: &[PlayerEvent]) -> (u64, EndReason) {
        match events.first() {
            Some(PlayerEvent::TrackEnded {
                listened, reason, ..
            }) => (listened.as_secs(), *reason),
            other => panic!("atteso TrackEnded, trovato {other:?}"),
        }
    }

    #[test]
    fn listened_time_excludes_pauses() {
        let mut h = Harness::new();
        let started = h.at(0, playing(0));
        assert!(matches!(
            started[0],
            PlayerEvent::TrackStarted { duration, .. } if duration.as_secs() == 200
        ));
        h.at(30, paused(30_000));
        let resumed = h.at(100, playing(30_000));
        assert!(matches!(resumed[..], [PlayerEvent::Resumed { .. }]));
        h.at(269, position(199_000));
        let events = h.at(270, end_of_track());
        assert_eq!(ended(&events), (200, EndReason::Finished));
        assert_eq!(events.len(), 1);
    }

    #[test]
    fn seeking_forward_does_not_add_listened_time() {
        let mut h = Harness::new();
        h.at(0, playing(0));
        h.at(
            10,
            EngineEvent::Seeked {
                play_request_id: 1,
                track_id: uri(),
                position_ms: 195_000,
            },
        );
        assert_eq!(ended(&h.at(15, end_of_track())), (15, EndReason::Finished));
    }

    #[test]
    fn loading_another_track_is_a_skip() {
        let mut h = Harness::new();
        h.at(0, playing(0));
        let events = h.at(12, EngineEvent::PlayRequestIdChanged { play_request_id: 2 });
        assert_eq!(ended(&events), (12, EndReason::Skipped));
    }

    #[test]
    fn loading_after_the_end_is_not_a_skip() {
        let mut h = Harness::new();
        h.at(0, playing(0));
        h.at(199, position(199_000));
        h.at(200, end_of_track());
        let events = h.at(
            201,
            EngineEvent::PlayRequestIdChanged { play_request_id: 2 },
        );
        assert!(events.is_empty());
    }

    #[test]
    fn early_end_is_a_failure() {
        let mut h = Harness::new();
        h.at(0, playing(0));
        h.at(50, position(50_000));
        let events = h.at(51, end_of_track());
        assert_eq!(ended(&events), (51, EndReason::Failed));
        assert!(matches!(events[1], PlayerEvent::Error { .. }));
    }

    #[test]
    fn loading_paused_does_not_start_a_listen() {
        let mut h = Harness::new();
        assert!(matches!(
            h.at(0, paused(60_000))[..],
            [PlayerEvent::Paused { .. }]
        ));
        assert!(matches!(
            h.at(5, playing(60_000))[0],
            PlayerEvent::TrackStarted { .. }
        ));
    }
}
