//! Implementazione di [`player_core::Player`] basata su librespot.
//!
//! È l'unico crate che può nominare librespot: nessuno dei suoi tipi deve
//! comparire nell'interfaccia pubblica.

mod events;
mod login;

pub use login::{LoginError, login_with_browser, resume_login};

use std::{sync::Arc, time::Duration};

use librespot_core::{Session, SpotifyUri};
use librespot_playback::{
    audio_backend,
    config::{AudioFormat, Bitrate, PlayerConfig},
    mixer::{Mixer, MixerConfig, softmixer::SoftMixer},
    player::Player as Engine,
};
use player_core::{EventSender, Player, PlayerError, TrackUri};

/// Ogni quanto librespot comunica la posizione durante l'ascolto.
const POSITION_INTERVAL: Duration = Duration::from_secs(1);

pub struct LibrespotPlayer {
    engine: Arc<Engine>,
    mixer: SoftMixer,
}

impl LibrespotPlayer {
    /// Va chiamata dentro un runtime tokio: avvia il task che traduce gli eventi.
    fn new(session: Session, events: EventSender) -> Result<Self, LoginError> {
        let sink = audio_backend::find(None).ok_or(LoginError::NoAudioBackend)?;
        let mixer = SoftMixer::open(MixerConfig::default()).map_err(LoginError::connection)?;
        let config = PlayerConfig {
            bitrate: Bitrate::Bitrate320,
            position_update_interval: Some(POSITION_INTERVAL),
            ..PlayerConfig::default()
        };
        let engine = Engine::new(config, session, mixer.get_soft_volume(), move || {
            // F32 è il formato nativo di Windows: con S16 librespot deve ripiegare.
            sink(None, AudioFormat::F32)
        });
        tokio::spawn(events::forward(engine.get_player_event_channel(), events));
        Ok(Self { engine, mixer })
    }

    /// librespot scarta in silenzio i comandi se il suo thread è morto (per esempio
    /// perché manca un dispositivo audio): qui diventa un errore visibile.
    fn engine(&self) -> Result<&Engine, PlayerError> {
        if self.engine.is_invalid() {
            Err(PlayerError::NotRunning)
        } else {
            Ok(&self.engine)
        }
    }

    fn start(
        &self,
        track: &TrackUri,
        playing: bool,
        position: Duration,
    ) -> Result<(), PlayerError> {
        let uri =
            SpotifyUri::from_uri(track.as_str()).map_err(|e| PlayerError::Backend(Box::new(e)))?;
        self.engine()?.load(uri, playing, millis(position));
        Ok(())
    }
}

impl Player for LibrespotPlayer {
    fn load(&self, track: &TrackUri, position: Duration) -> Result<(), PlayerError> {
        self.start(track, false, position)
    }

    fn play(&self, track: &TrackUri) -> Result<(), PlayerError> {
        self.start(track, true, Duration::ZERO)
    }

    fn pause(&self) -> Result<(), PlayerError> {
        self.engine()?.pause();
        Ok(())
    }

    fn resume(&self) -> Result<(), PlayerError> {
        self.engine()?.play();
        Ok(())
    }

    fn seek(&self, position: Duration) -> Result<(), PlayerError> {
        self.engine()?.seek(millis(position));
        Ok(())
    }

    fn stop(&self) -> Result<(), PlayerError> {
        self.engine()?.stop();
        Ok(())
    }

    fn set_volume(&self, volume: u16) -> Result<(), PlayerError> {
        self.mixer.set_volume(volume);
        Ok(())
    }
}

impl Drop for LibrespotPlayer {
    fn drop(&mut self) {
        // Chiude l'ascolto in corso con un evento `TrackEnded`.
        self.engine.stop();
    }
}

/// librespot usa `u32` millisecondi: oltre 49 giorni si ferma al massimo.
fn millis(d: Duration) -> u32 {
    u32::try_from(d.as_millis()).unwrap_or(u32::MAX)
}
