use std::time::{Duration, SystemTime};

use tokio::sync::mpsc;

use crate::TrackUri;

/// Ciò che succede nel motore audio.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlayerEvent {
    /// È partito l'ascolto di un nuovo brano (non la ripresa dopo una pausa).
    TrackStarted {
        track: TrackUri,
        started_at: SystemTime,
        duration: Duration,
    },
    Paused {
        position: Duration,
    },
    Resumed {
        position: Duration,
    },
    /// Posizione corrente: periodica durante l'ascolto e dopo ogni seek.
    Position {
        position: Duration,
    },
    /// Fine di un ascolto, con i dati che serviranno per la cronologia.
    TrackEnded {
        track: TrackUri,
        started_at: SystemTime,
        /// Tempo davvero ascoltato: esclude le pause e le parti saltate con seek.
        listened: Duration,
        reason: EndReason,
    },
    /// Testo già pronto per l'utente; `track` manca se l'errore non riguarda un brano.
    Error {
        track: Option<TrackUri>,
        message: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EndReason {
    /// Arrivato alla fine da solo.
    Finished,
    /// Sostituito da un altro brano prima della fine.
    Skipped,
    /// Fermato con `stop` o chiudendo l'app.
    Stopped,
    /// Interrotto da un errore.
    Failed,
}

pub type EventSender = mpsc::UnboundedSender<PlayerEvent>;
pub type EventReceiver = mpsc::UnboundedReceiver<PlayerEvent>;

/// Canale senza limite: gli eventi sono pochi al secondo e chi li emette
/// (il motore audio) non deve mai aspettare la UI.
pub fn event_channel() -> (EventSender, EventReceiver) {
    mpsc::unbounded_channel()
}
