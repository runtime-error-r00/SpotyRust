use std::time::{Duration, Instant, SystemTime};

use crate::{EndReason, PlayerEvent, TrackUri};

/// Segue l'ascolto in corso e ne misura la durata effettiva, pause escluse.
///
/// Condiviso dai backend, così `TrackStarted` e `TrackEnded` hanno ovunque lo
/// stesso significato.
#[derive(Default)]
pub struct ListenTracker {
    current: Option<Listen>,
}

struct Listen {
    track: TrackUri,
    started_at: SystemTime,
    /// Tempo accumulato fino all'ultima pausa.
    listened: Duration,
    /// Da quando suona senza interruzioni; `None` in pausa.
    playing_since: Option<Instant>,
}

impl ListenTracker {
    pub fn track(&self) -> Option<&TrackUri> {
        self.current.as_ref().map(|listen| &listen.track)
    }

    /// Da chiamare dopo aver chiuso l'ascolto precedente con [`Self::end`].
    pub fn start(&mut self, track: TrackUri, duration: Duration, now: Instant) -> PlayerEvent {
        let started_at = SystemTime::now();
        self.current = Some(Listen {
            track: track.clone(),
            started_at,
            listened: Duration::ZERO,
            playing_since: Some(now),
        });
        PlayerEvent::TrackStarted {
            track,
            started_at,
            duration,
        }
    }

    pub fn pause(&mut self, now: Instant) {
        if let Some(listen) = &mut self.current
            && let Some(since) = listen.playing_since.take()
        {
            listen.listened += now - since;
        }
    }

    pub fn resume(&mut self, now: Instant) {
        if let Some(listen) = &mut self.current {
            listen.playing_since.get_or_insert(now);
        }
    }

    /// Chiude l'ascolto in corso; `None` se era già chiuso.
    pub fn end(&mut self, reason: EndReason, now: Instant) -> Option<PlayerEvent> {
        self.pause(now);
        self.current.take().map(|listen| PlayerEvent::TrackEnded {
            track: listen.track,
            started_at: listen.started_at,
            listened: listen.listened,
            reason,
        })
    }
}
