//! Contratto tra l'applicazione e il motore audio.
//!
//! L'app conosce solo questo crate: per cambiare backend basta un'altra
//! implementazione di [`Player`].

mod event;
mod listen;
mod track;

pub use event::{
    EndReason, EventReceiver, EventSender, PlayerEvent, QueueItem, Repeat, event_channel,
};
pub use listen::ListenTracker;
pub use track::{InvalidTrackUri, TrackUri};

use std::time::Duration;

/// Comandi verso il motore audio.
///
/// I metodi non sono `async` perché accodano il comando e ritornano subito:
/// si possono chiamare dal thread della UI. L'esito reale arriva come
/// [`PlayerEvent`] sul canale passato al backend alla creazione.
///
/// `Send + Sync` permette di condividere un `Arc<dyn Player>` tra UI e task async.
pub trait Player: Send + Sync {
    /// Carica il brano in pausa alla posizione indicata.
    fn load(&self, track: &TrackUri, position: Duration) -> Result<(), PlayerError>;
    /// Carica il brano e lo avvia dall'inizio.
    fn play(&self, track: &TrackUri) -> Result<(), PlayerError>;
    fn pause(&self) -> Result<(), PlayerError>;
    /// Riprende il brano già caricato.
    fn resume(&self) -> Result<(), PlayerError>;
    fn seek(&self, position: Duration) -> Result<(), PlayerError>;
    /// Ferma la riproduzione e scarica il brano.
    fn stop(&self) -> Result<(), PlayerError>;
    /// Da 0 (muto) a `u16::MAX` (massimo): ogni valore del tipo è valido.
    fn set_volume(&self, volume: u16) -> Result<(), PlayerError>;
    fn next(&self) -> Result<(), PlayerError>;
    /// Torna al brano precedente o all'inizio di quello corrente.
    fn previous(&self) -> Result<(), PlayerError>;
    fn set_shuffle(&self, enabled: bool) -> Result<(), PlayerError>;
    fn set_repeat(&self, repeat: Repeat) -> Result<(), PlayerError>;
    fn add_to_queue(&self, track: &TrackUri) -> Result<(), PlayerError>;
    /// Sposta qui la musica che suona su un altro dispositivo.
    fn play_here(&self) -> Result<(), PlayerError>;
}

#[derive(Debug, thiserror::Error)]
pub enum PlayerError {
    /// Il motore audio non accetta più comandi.
    #[error("il motore audio non è attivo")]
    NotRunning,
    /// Errore specifico del backend, senza esporne i tipi all'app.
    #[error("errore del motore audio: {0}")]
    Backend(#[source] Box<dyn std::error::Error + Send + Sync>),
}
