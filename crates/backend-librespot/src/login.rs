//! Accesso a Spotify.
//!
//! La prima volta passa dal browser (OAuth con PKCE): l'app non vede mai la
//! password. Spotify restituisce poi credenziali riutilizzabili, che librespot
//! salva in `credentials.json` e che bastano per gli avvii successivi.

use std::{path::Path, time::Duration};

use librespot_core::{
    Session, SessionConfig, authentication::Credentials, cache::Cache, error::ErrorKind,
};
use librespot_oauth::{OAuthClientBuilder, OAuthToken};
use player_core::EventSender;

use crate::LibrespotPlayer;

/// Indirizzo registrato per il client ID di librespot: non si può cambiare.
const REDIRECT_ADDR: &str = "127.0.0.1:8898";
const BROWSER_TIMEOUT: Duration = Duration::from_secs(5 * 60);
const DONE_PAGE: &str = "<!doctype html><meta charset=utf-8><title>spotyrust</title>\
    <p>Puoi chiudere questa pagina e tornare a spotyrust.";

#[derive(Debug, thiserror::Error)]
pub enum LoginError {
    #[error("accesso nel browser non riuscito: {0}")]
    Browser(String),
    #[error("tempo scaduto: accesso nel browser non completato")]
    BrowserTimeout,
    #[error("Spotify ha rifiutato l'accesso: {0}")]
    Rejected(String),
    #[error("connessione a Spotify non riuscita: {0}")]
    Connection(String),
    #[error("cartella delle credenziali non protetta: {0}")]
    CredentialsDir(#[source] std::io::Error),
    #[error("nessun sistema audio disponibile")]
    NoAudioBackend,
}

impl LoginError {
    pub(crate) fn connection(e: librespot_core::Error) -> Self {
        match e.kind {
            ErrorKind::PermissionDenied => Self::Rejected(e.error.to_string()),
            _ => Self::Connection(e.error.to_string()),
        }
    }
}

/// Riprende l'accesso salvato in `dir`. `None` se non c'è o non è più valido:
/// in quel caso serve [`login_with_browser`].
pub async fn resume_login(
    dir: &Path,
    events: EventSender,
) -> Result<Option<LibrespotPlayer>, LoginError> {
    let cache = open_cache(dir)?;
    let Some(credentials) = cache.credentials() else {
        return Ok(None);
    };
    match connect(cache, credentials, events).await {
        Ok(player) => Ok(Some(player)),
        Err(LoginError::Rejected(_)) => Ok(None),
        Err(e) => Err(e),
    }
}

/// Apre il browser, attende l'accesso e salva le credenziali in `dir`.
pub async fn login_with_browser(
    dir: &Path,
    events: EventSender,
) -> Result<LibrespotPlayer, LoginError> {
    let cache = open_cache(dir)?;
    let token = browser_token(SessionConfig::default().client_id).await?;
    let credentials = Credentials::with_access_token(token.access_token);
    connect(cache, credentials, events).await
}

fn open_cache(dir: &Path) -> Result<Cache, LoginError> {
    let cache = Cache::new(Some(dir), None, None, None).map_err(LoginError::connection)?;
    // librespot 0.8 crea il file leggibile da tutti: su Linux chiudiamo la cartella.
    // Su Windows AppData è già accessibile solo all'utente.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
            .map_err(LoginError::CredentialsDir)?;
    }
    Ok(cache)
}

async fn connect(
    cache: Cache,
    credentials: Credentials,
    events: EventSender,
) -> Result<LibrespotPlayer, LoginError> {
    let session = Session::new(SessionConfig::default(), Some(cache));
    session
        .connect(credentials, true)
        .await
        .map_err(LoginError::connection)?;
    LibrespotPlayer::new(session, events)
}

async fn browser_token(client_id: String) -> Result<OAuthToken, LoginError> {
    // L'attesa del browser blocca il thread: va fuori dai thread async.
    let mut login = tokio::task::spawn_blocking(move || {
        OAuthClientBuilder::new(
            &client_id,
            &format!("http://{REDIRECT_ADDR}/login"),
            vec!["streaming"],
        )
        .open_in_browser()
        .with_custom_message(DONE_PAGE)
        .build()?
        .get_access_token()
    });
    match tokio::time::timeout(BROWSER_TIMEOUT, &mut login).await {
        Ok(Ok(result)) => result.map_err(|e| LoginError::Browser(e.to_string())),
        Ok(Err(e)) => Err(LoginError::Browser(e.to_string())),
        Err(_) => {
            // librespot non ha un modo per annullare: una connessione vuota
            // sblocca il suo server locale e libera la porta per un nuovo tentativo.
            let _ = tokio::net::TcpStream::connect(REDIRECT_ADDR).await;
            Err(LoginError::BrowserTimeout)
        }
    }
}
