//! Libreria, playlist e ricerca tramite la Web API di Spotify.
//!
//! rspotify gestisce accesso, rinnovo del token e HTTP. Le risposte le leggiamo con
//! modelli nostri: in memoria resta solo ciò che l'app mostra, e un campo mancante
//! non interrompe il programma (i modelli di rspotify in alcuni casi vanno in panic).

mod login;
mod model;

use std::path::PathBuf;

use rspotify::{
    AuthCodePkceSpotify, ClientError, Config, Credentials, OAuth,
    http::{HttpError, Query},
    prelude::*,
    scopes,
};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tokio::sync::Mutex;

pub use model::{Collection, CollectionKind, Found, Track, TrackPage};

const SAVED_PAGE: u32 = 50;
/// Massimo accettato da Spotify per gli album di un artista.
const ARTIST_ALBUMS_PAGE: u32 = 10;
const PLAYLIST_PAGE: u32 = 100;
/// Massimo di brani per richiesta quando si aggiungono a una playlist.
const ADD_LIMIT: usize = 100;
/// Massimo accettato da Spotify per la ricerca.
const SEARCH_LIMIT: &str = "10";
/// Chiede solo i campi usati: le risposte complete sono molte volte più grandi.
const PLAYLIST_FIELDS: &str = "next,items(\
    item(uri,name,duration_ms,artists(name),album(name,images)),\
    track(uri,name,duration_ms,artists(name),album(name,images)))";

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("accesso scaduto: collega di nuovo la libreria")]
    LoginExpired,
    #[error("accesso rifiutato: {0}")]
    Denied(String),
    #[error("accesso non completato in tempo")]
    Timeout,
    #[error("Client ID non valido")]
    InvalidClientId,
    #[error("connessione a Spotify non riuscita")]
    Offline,
    #[error("troppe richieste: riprova tra {0} secondi")]
    RateLimited(u64),
    #[error("Spotify non permette di aprire questo contenuto")]
    Forbidden,
    #[error("contenuto non trovato")]
    NotFound,
    #[error("Oxide non compare tra i dispositivi Spotify: riavvia l'app")]
    NoDevice,
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error("risposta di Spotify non valida: {0}")]
    Invalid(String),
}

impl From<ClientError> for Error {
    fn from(error: ClientError) -> Self {
        match error {
            ClientError::InvalidToken => Self::LoginExpired,
            ClientError::Http(error) => match *error {
                HttpError::Client(_) => Self::Offline,
                HttpError::StatusCode(response) => match response.status().as_u16() {
                    401 => Self::LoginExpired,
                    403 => Self::Forbidden,
                    404 => Self::NotFound,
                    429 => Self::RateLimited(
                        response
                            .headers()
                            .get("retry-after")
                            .and_then(|value| value.to_str().ok()?.parse().ok())
                            .unwrap_or(30),
                    ),
                    status => Self::Invalid(format!("stato HTTP {status}")),
                },
            },
            error => Self::Invalid(error.to_string()),
        }
    }
}

pub struct Client {
    spotify: AuthCodePkceSpotify,
    /// Ogni rinnovo invalida il token precedente: due rinnovi insieme farebbero
    /// perdere l'accesso.
    refresh: Mutex<()>,
}

impl Client {
    /// Riprende l'accesso salvato in `token_file`; `None` se bisogna rifarlo.
    pub async fn resume(client_id: &str, token_file: PathBuf) -> Option<Self> {
        let spotify = new_spotify(client_id, token_file);
        match spotify.read_token_cache(true).await {
            Ok(token) => Some(Self::new(AuthCodePkceSpotify::from_token_with_config(
                token?,
                spotify.creds,
                spotify.oauth,
                spotify.config,
            ))),
            Err(e) => {
                log::info!("nessun accesso alla Web API da riprendere: {e}");
                None
            }
        }
    }

    /// Accesso tramite browser: `open` riceve l'indirizzo da aprire.
    pub async fn login(
        client_id: &str,
        token_file: PathBuf,
        open: impl FnOnce(&str) -> std::io::Result<()>,
    ) -> Result<Self, Error> {
        let mut spotify = new_spotify(client_id, token_file);
        let callback = login::Callback::bind().await?;
        spotify.oauth.redirect_uri = callback.redirect_uri()?;
        open(&spotify.get_authorize_url(None)?)?;
        let code = callback.wait(&spotify.oauth.state).await?;
        spotify.request_token(&code).await?;
        Ok(Self::new(spotify))
    }

    fn new(spotify: AuthCodePkceSpotify) -> Self {
        Self {
            spotify,
            refresh: Mutex::new(()),
        }
    }

    /// Playlist proprie e seguite.
    pub async fn playlists(&self) -> Result<Vec<Collection>, Error> {
        self.all("me/playlists", SAVED_PAGE, &[], model::playlist)
            .await
    }

    pub async fn saved_albums(&self) -> Result<Vec<Collection>, Error> {
        self.all("me/albums", SAVED_PAGE, &[], model::saved_album)
            .await
    }

    pub async fn followed_artists(&self) -> Result<Vec<Collection>, Error> {
        let mut all = vec![];
        let mut after: Option<String> = None;
        loop {
            let limit = SAVED_PAGE.to_string();
            let mut query = Query::from([("type", "artist"), ("limit", &*limit)]);
            if let Some(after) = &after {
                query.insert("after", after.as_str());
            }
            let page: model::Followed = self.get("me/following", &query).await?;
            let page = page.artists;
            all.extend(page.items.into_iter().flatten().filter_map(model::artist));
            after = page.cursors.and_then(|cursors| cursors.after);
            if page.next.is_none() || after.is_none() {
                return Ok(all);
            }
        }
    }

    /// Album e singoli, senza le raccolte in cui l'artista compare soltanto.
    pub async fn artist_albums(&self, id: &str) -> Result<Vec<Collection>, Error> {
        let path = format!("artists/{id}/albums");
        let groups = [("include_groups", "album,single")];
        self.all(&path, ARTIST_ALBUMS_PAGE, &groups, model::album)
            .await
    }

    /// Una pagina di brani a partire da `offset`.
    pub async fn tracks(&self, collection: &Collection, offset: u32) -> Result<TrackPage, Error> {
        let (path, limit) = match &collection.kind {
            CollectionKind::Saved => ("me/tracks".to_owned(), SAVED_PAGE),
            CollectionKind::Album(id) => (format!("albums/{id}/tracks"), SAVED_PAGE),
            CollectionKind::Playlist(id) => (format!("playlists/{id}/items"), PLAYLIST_PAGE),
            CollectionKind::Artist(_) => {
                return Ok(TrackPage {
                    tracks: vec![],
                    next_offset: None,
                });
            }
        };
        let (limit_text, offset_text) = (limit.to_string(), offset.to_string());
        let mut query = Query::from([("limit", &*limit_text), ("offset", &*offset_text)]);
        if let CollectionKind::Playlist(_) = collection.kind {
            query.insert("fields", PLAYLIST_FIELDS);
        }
        let page = match collection.kind {
            CollectionKind::Album(_) => self.get(&path, &query).await?,
            _ => model::entries(self.get(&path, &query).await?),
        };
        Ok(model::track_page(page, collection, offset + limit))
    }

    pub async fn search(&self, text: &str) -> Result<Found, Error> {
        let query = Query::from([
            ("q", text),
            ("type", "track,album"),
            ("limit", SEARCH_LIMIT),
        ]);
        self.get("search", &query).await.map(model::found)
    }

    /// Un singolo brano, per mostrare ciò che è stato avviato da un altro dispositivo.
    pub async fn track(&self, id: &str) -> Result<Option<Track>, Error> {
        let track = self.get(&format!("tracks/{id}"), &Query::new()).await?;
        Ok(model::track(track))
    }

    async fn all<T: DeserializeOwned>(
        &self,
        path: &str,
        limit: u32,
        extra: &[(&str, &str)],
        convert: fn(T) -> Option<Collection>,
    ) -> Result<Vec<Collection>, Error> {
        let mut all = vec![];
        let mut offset = 0;
        loop {
            let (limit_text, offset_text) = (limit.to_string(), offset.to_string());
            let mut query = Query::from([("limit", &*limit_text), ("offset", &*offset_text)]);
            query.extend(extra.iter().copied());
            let page: model::Page<T> = self.get(path, &query).await?;
            all.extend(page.items.into_iter().flatten().filter_map(convert));
            if page.next.is_none() {
                return Ok(all);
            }
            offset += limit;
        }
    }

    /// Avvia `uris`, oppure `context` (playlist o album) dal brano `start`, sul
    /// dispositivo chiamato `device`.
    pub async fn play(
        &self,
        device: &str,
        context: Option<&str>,
        uris: &[String],
        start: Option<&str>,
    ) -> Result<(), Error> {
        let devices: model::Devices = self.get("me/player/devices", &Query::new()).await?;
        let id = devices.id_of(device).ok_or(Error::NoDevice)?;
        let mut body = match context {
            Some(context) => json!({ "context_uri": context }),
            None => json!({ "uris": uris }),
        };
        if let Some(start) = start {
            body["offset"] = json!({ "uri": start });
        }
        self.reauth().await?;
        let path = format!("me/player/play?device_id={id}");
        self.spotify.api_put(&path, &body).await?;
        Ok(())
    }

    /// Se il brano è tra quelli salvati.
    pub async fn is_saved(&self, uri: &str) -> Result<bool, Error> {
        let query = Query::from([("uris", uri)]);
        let saved: Vec<bool> = self.get("me/library/contains", &query).await?;
        Ok(saved.first().copied().unwrap_or(false))
    }

    pub async fn set_saved(&self, uri: &str, saved: bool) -> Result<(), Error> {
        self.reauth().await?;
        let path = format!("me/library?uris={uri}");
        if saved {
            self.spotify.api_put(&path, &json!({})).await?;
        } else {
            self.spotify.api_delete(&path, &json!({})).await?;
        }
        Ok(())
    }

    /// Crea una playlist privata con questi brani.
    pub async fn create_playlist(&self, name: &str, uris: &[String]) -> Result<(), Error> {
        self.reauth().await?;
        let body = json!({ "name": name, "public": false });
        let created: Value = parse(&self.spotify.api_post("me/playlists", &body).await?)?;
        let id = created["id"]
            .as_str()
            .ok_or_else(|| Error::Invalid("playlist senza id".to_owned()))?;
        for chunk in uris.chunks(ADD_LIMIT) {
            self.reauth().await?;
            let path = format!("playlists/{id}/items");
            self.spotify
                .api_post(&path, &json!({ "uris": chunk }))
                .await?;
        }
        Ok(())
    }

    async fn get<T: DeserializeOwned>(&self, path: &str, query: &Query<'_>) -> Result<T, Error> {
        self.reauth().await?;
        parse(&self.spotify.api_get(path, query).await?)
    }

    async fn reauth(&self) -> Result<(), Error> {
        let _guard = self.refresh.lock().await;
        self.spotify
            .auto_reauth()
            .await
            .map_err(|error| match Error::from(error) {
                // Così Spotify risponde quando il token di rinnovo non vale più.
                Error::Invalid(_) => Error::LoginExpired,
                error => error,
            })
    }
}

fn parse<T: DeserializeOwned>(text: &str) -> Result<T, Error> {
    serde_json::from_str(text).map_err(|e| Error::Invalid(e.to_string()))
}

fn new_spotify(client_id: &str, token_file: PathBuf) -> AuthCodePkceSpotify {
    let oauth = OAuth {
        scopes: scopes!(
            "playlist-read-private",
            "playlist-read-collaborative",
            "user-library-read",
            "user-follow-read",
            // Riproduzione da un brano preciso e tasto "+".
            "user-read-playback-state",
            "user-modify-playback-state",
            "user-library-modify",
            "playlist-modify-private"
        ),
        ..Default::default()
    };
    let config = Config {
        cache_path: token_file,
        token_cached: true,
        ..Default::default()
    };
    AuthCodePkceSpotify::with_config(Credentials::new_pkce(client_id), oauth, config)
}

/// Un Client ID di Spotify: 32 cifre esadecimali.
pub fn check_client_id(text: &str) -> Result<&str, Error> {
    let id = text.trim();
    if id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit()) {
        Ok(id)
    } else {
        Err(Error::InvalidClientId)
    }
}
