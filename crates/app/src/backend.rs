//! Unico punto dell'app che sceglie il backend audio: il resto conosce solo
//! il trait [`Player`].

use std::{path::Path, sync::Arc};

use backend_librespot::{LoginError, login_with_browser, resume_login};
use player_core::{EventSender, Player};

/// Riprende l'accesso salvato; `None` se bisogna accedere dal browser.
pub async fn resume(
    dir: &Path,
    events: EventSender,
) -> Result<Option<Arc<dyn Player>>, LoginError> {
    let player = resume_login(dir, events).await?;
    Ok(player.map(|player| Arc::new(player) as Arc<dyn Player>))
}

pub async fn login(dir: &Path, events: EventSender) -> Result<Arc<dyn Player>, LoginError> {
    Ok(Arc::new(login_with_browser(dir, events).await?))
}
