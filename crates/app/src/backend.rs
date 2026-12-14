//! Unico punto dell'app che nomina i backend audio: il resto conosce solo il
//! trait [`Player`].

use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use backend_librespot::{LoginError, login_with_browser, resume_login};
use backend_soloist::{SoloistError, SoloistPlayer};
use player_core::{EventSender, Player};

use crate::config::Paths;

pub use backend_soloist::DEVICE_NAME;

pub async fn save_soloist_key(paths: &Paths, exe: &Path, key: &str) -> Result<(), SoloistError> {
    backend_soloist::save_api_key(exe, &paths.soloist_data, key).await
}

/// Avvia Soloist; `on_pairing` segnala che l'utente deve abbinarlo dall'app Spotify.
/// Restituisce anche i giorni che mancano alla scadenza di questa versione.
pub async fn soloist(
    paths: &Paths,
    exe: PathBuf,
    events: EventSender,
    on_pairing: impl FnOnce(),
) -> Result<(Arc<dyn Player>, Option<u32>), SoloistError> {
    let config = backend_soloist::Config {
        exe,
        data_dir: paths.soloist_data.clone(),
        cache_dir: paths.soloist_cache.clone(),
    };
    let player = SoloistPlayer::start(config, events, on_pairing).await?;
    let expires_in_days = player.expires_in_days();
    Ok((Arc::new(player), expires_in_days))
}

/// Riprende l'accesso salvato di librespot; `None` se bisogna passare dal browser.
pub async fn librespot_resume(
    paths: &Paths,
    events: EventSender,
) -> Result<Option<Arc<dyn Player>>, LoginError> {
    let player = resume_login(&paths.config_dir, events).await?;
    Ok(player.map(|player| Arc::new(player) as Arc<dyn Player>))
}

pub async fn librespot_login(
    paths: &Paths,
    events: EventSender,
) -> Result<Arc<dyn Player>, LoginError> {
    Ok(Arc::new(
        login_with_browser(&paths.config_dir, events).await?,
    ))
}
