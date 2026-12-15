//! Playlist, album, brani e ricerca. Tutto qui gira sul thread della UI: la rete
//! lavora su tokio e il risultato si attende senza bloccare la finestra.

use std::{
    cell::{Cell, RefCell},
    path::PathBuf,
    rc::Rc,
    sync::Arc,
    time::Duration,
};

use player_core::{QueueItem, TrackUri};
use slint::{ComponentHandle, Image, Model, ModelRc, SharedString, VecModel, Weak};
use spotify_api::{Client, Collection, CollectionKind, Error, Track};
use tokio::runtime::Handle;

use crate::{
    backend::DEVICE_NAME,
    clock,
    config::{Config, Paths},
    connector::SharedPlayer,
    covers::{Covers, Pixels},
    media::Media,
    ui::{CollectionItem, LibraryState, MainWindow, QueueRow, TrackItem, View},
};

/// Attesa dopo l'ultimo tasto, per non inviare una richiesta a lettera.
const SEARCH_DELAY: Duration = Duration::from_millis(300);
/// Ogni quanto riprovare a caricare le playlist se all'avvio mancava la rete.
const OFFLINE_RETRY: Duration = Duration::from_secs(15);

/// Misure in pixel logici, le stesse dei file .slint.
// Le playlist compaiono a 24 px nella colonna e a 40 px nella loro pagina.
const NAV_COVER: f32 = 40.0;
const GRID_COVER: f32 = 140.0;
const RESULT_COVER: f32 = 32.0;
const ALBUM_COVER: f32 = 40.0;
const PLAYER_COVER: f32 = 52.0;
const HEADER_COVER: f32 = 104.0;
const QUEUE_COVER: f32 = 32.0;

/// I brani salvati non hanno un URI da riprodurre come contesto: si passano i brani,
/// a partire da quello scelto.
// shortcut: dopo questi brani la riproduzione non prosegue nei salvati; da rivedere se
// Spotify documenta un contesto per i brani salvati.
const SAVED_PLAY_LIMIT: usize = 100;
const DEFAULT_PLAYLIST_NAME: &str = "Coda di Oxide";

const NO_PLAYLIST: i32 = -1;
const SAVED_TRACKS: i32 = -2;

pub struct Library {
    window: Weak<MainWindow>,
    runtime: Handle,
    paths: Paths,
    covers: Covers,
    player: SharedPlayer,
    client: RefCell<Option<Arc<Client>>>,
    queue: Rc<VecModel<QueueRow>>,
    playlists: Shelf,
    albums: Shelf,
    found_albums: Shelf,
    artists: Shelf,
    /// Album dell'artista aperto.
    artist_albums: Shelf,
    /// Copertine grandi della pagina a griglia aperta, e da quale elenco vengono.
    /// Vuoto quando la griglia non si vede, così la RAM torna libera.
    grid: Shelf,
    grid_source: Cell<Option<Field>>,
    found_tracks: Rc<VecModel<TrackItem>>,
    /// Tutti i brani della raccolta aperta; `shown` contiene quelli che passano il filtro.
    tracks: RefCell<Vec<TrackItem>>,
    shown: Rc<VecModel<TrackItem>>,
    opened: RefCell<Option<Collection>>,
    /// Cambiano a ogni richiesta nuova: le risposte di quelle vecchie si scartano.
    open_request: Cell<u32>,
    search_request: Cell<u32>,
    pub media: Media,
}

/// Un elenco di raccolte e le righe che lo mostrano, nello stesso ordine.
struct Shelf {
    collections: RefCell<Vec<Collection>>,
    items: Rc<VecModel<CollectionItem>>,
    cover_size: f32,
}

impl Shelf {
    fn new(cover_size: f32) -> Self {
        Self {
            collections: RefCell::default(),
            items: Rc::default(),
            cover_size,
        }
    }

    fn model(&self) -> ModelRc<CollectionItem> {
        self.items.clone().into()
    }
}

impl Library {
    pub fn new(
        window: &MainWindow,
        runtime: Handle,
        paths: Paths,
        covers: Covers,
        player: SharedPlayer,
    ) -> Rc<Self> {
        let library = Rc::new(Self {
            window: window.as_weak(),
            runtime,
            paths,
            covers,
            player,
            client: RefCell::default(),
            queue: Rc::default(),
            playlists: Shelf::new(NAV_COVER),
            albums: Shelf::new(ALBUM_COVER),
            found_albums: Shelf::new(ALBUM_COVER),
            artists: Shelf::new(ALBUM_COVER),
            artist_albums: Shelf::new(ALBUM_COVER),
            grid: Shelf::new(GRID_COVER),
            grid_source: Cell::default(),
            found_tracks: Rc::default(),
            tracks: RefCell::default(),
            shown: Rc::default(),
            opened: RefCell::default(),
            open_request: Cell::default(),
            search_request: Cell::default(),
            media: Media::default(),
        });
        window.set_playlists(library.playlists.model());
        window.set_albums(library.albums.model());
        window.set_found_albums(library.found_albums.model());
        window.set_artists(library.artists.model());
        window.set_artist_albums(library.artist_albums.model());
        window.set_grid_items(library.grid.model());
        window.set_found_tracks(library.found_tracks.clone().into());
        window.set_tracks(library.shown.clone().into());
        window.set_queue(library.queue.clone().into());
        library
    }

    /// Riprende l'accesso salvato, senza aprire il browser.
    pub async fn start(self: Rc<Self>) {
        let Ok(client_id) = self.client_id() else {
            return self.set_state(LibraryState::Unlinked);
        };
        self.with_window(|window| window.set_client_id(client_id.as_str().into()));
        let token_file = self.token_file();
        let client = self
            .run(async move { Ok(Client::resume(&client_id, token_file).await) })
            .await;
        match client {
            Some(Some(client)) => self.load(client).await,
            _ => self.set_state(LibraryState::Unlinked),
        }
    }

    /// Primo collegamento, o nuovo accesso quando quello salvato è scaduto.
    pub async fn connect(self: Rc<Self>, client_id: SharedString) {
        let client_id = match spotify_api::check_client_id(&client_id) {
            Ok(id) => id.to_owned(),
            Err(e) => return self.show_error(&e.to_string()),
        };
        let saved = Config::load(&self.paths).and_then(|mut config| {
            config.client_id.clone_from(&client_id);
            config.save(&self.paths)
        });
        if let Err(e) = saved {
            return self.show_error(&format!("{e:#}"));
        }
        self.show_error("");
        self.set_state(LibraryState::Waiting);
        let token_file = self.token_file();
        let client = self
            .run(async move {
                Client::login(&client_id, token_file, |url| open::that_detached(url)).await
            })
            .await;
        match client {
            Some(client) => self.load(client).await,
            None => self.set_state(LibraryState::Unlinked),
        }
    }

    async fn load(self: &Rc<Self>, client: Client) {
        self.set_state(LibraryState::Loading);
        let client = Arc::new(client);
        self.client.replace(Some(client.clone()));
        let request = client.clone();
        match self.run(async move { request.playlists().await }).await {
            Some(playlists) => self.fill(Field::Playlists, playlists),
            None => self.spawn(self.clone().retry_playlists(client)),
        }
        // Senza rete si entra lo stesso; con l'accesso scaduto `run` ha tolto il client.
        if self.client().is_some() {
            self.set_state(LibraryState::Ready);
        }
    }

    /// Senza mostrare altri errori: quello della prima richiesta è già a schermo.
    async fn retry_playlists(self: Rc<Self>, client: Arc<Client>) {
        loop {
            let request = client.clone();
            let attempt = self
                .runtime
                .spawn(async move {
                    tokio::time::sleep(OFFLINE_RETRY).await;
                    request.playlists().await
                })
                .await;
            // Accesso cambiato o scaduto nel frattempo: ci pensa chi l'ha cambiato.
            if !self
                .client()
                .is_some_and(|current| Arc::ptr_eq(&current, &client))
            {
                return;
            }
            match attempt {
                Ok(Ok(playlists)) => {
                    self.fill(Field::Playlists, playlists);
                    let offline = sentence(&Error::Offline.to_string());
                    self.with_window(|window| {
                        if window.get_error() == offline.as_str() {
                            window.set_error(Default::default());
                        }
                    });
                    return;
                }
                Ok(Err(Error::Offline)) => {}
                // Errore diverso dalla rete, o app in chiusura: riprovare non serve.
                _ => return,
            }
        }
    }

    pub fn show_playlist(self: &Rc<Self>, index: i32) {
        self.open_from(Field::Playlists, index);
    }

    pub fn show_album(self: &Rc<Self>, index: i32) {
        self.open_from(Field::Albums, index);
    }

    pub fn show_found_album(self: &Rc<Self>, index: i32) {
        self.open_from(Field::FoundAlbums, index);
    }

    pub fn show_saved(self: &Rc<Self>) {
        self.open(Collection::saved_tracks(), SAVED_TRACKS);
    }

    pub fn show_albums(self: &Rc<Self>) {
        self.with_window(|window| window.set_view(View::Albums));
        let (library, Some(client)) = (self.clone(), self.client()) else {
            return;
        };
        self.spawn(async move {
            if let Some(albums) = library
                .run(async move { client.saved_albums().await })
                .await
            {
                // Ricostruire righe uguali farebbe perdere lo scorrimento.
                if *library.albums.collections.borrow() != albums {
                    library.fill(Field::Albums, albums);
                }
            }
        });
    }

    /// Riempie la griglia se la pagina aperta ne mostra una, altrimenti la svuota.
    pub fn update_grid(self: &Rc<Self>) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let source = match window.get_view() {
            _ if !window.get_grid() => None,
            View::Playlists => Some(Field::Playlists),
            View::Albums => Some(Field::Albums),
            View::Artists => Some(Field::Artists),
            _ => None,
        };
        if source != self.grid_source.get() {
            self.grid_source.set(source);
            let collections = source
                .map(|field| self.shelf(field).collections.borrow().clone())
                .unwrap_or_default();
            self.fill(Field::Grid, collections);
        }
    }

    pub fn show_artists(self: &Rc<Self>) {
        self.with_window(|window| window.set_view(View::Artists));
        let (library, Some(client)) = (self.clone(), self.client()) else {
            return;
        };
        self.spawn(async move {
            if let Some(artists) = library
                .run(async move { client.followed_artists().await })
                .await
                && *library.artists.collections.borrow() != artists
            {
                library.fill(Field::Artists, artists);
            }
        });
    }

    /// Pagina dell'artista: i suoi album. Riproduci avvia l'artista come contesto.
    pub fn show_artist(self: &Rc<Self>, index: i32) {
        let artist = usize::try_from(index)
            .ok()
            .and_then(|index| self.artists.collections.borrow().get(index).cloned());
        let (Some(artist), Some(client)) = (artist, self.client()) else {
            return;
        };
        let request = next(&self.open_request);
        // Senza brani, Riproduci non indica da dove partire.
        self.tracks.borrow_mut().clear();
        self.shown.set_vec(vec![]);
        self.fill(Field::ArtistAlbums, vec![]);
        self.opened.replace(Some(artist.clone()));
        self.with_window(|window| {
            window.set_view_title(artist.title.as_str().into());
            window.set_view_subtitle("Artista".into());
            window.set_view_cover(Image::default());
            window.set_open_playlist(NO_PLAYLIST);
            window.set_view(View::Artist);
        });
        let library = self.clone();
        self.spawn(async move {
            if let Some(url) = artist.cover.clone()
                && let Some(image) = library.cover(url, HEADER_COVER).await
                && library.open_request.get() == request
            {
                library.with_window(|window| window.set_view_cover(image));
            }
        });
        let library = self.clone();
        self.spawn(async move {
            let CollectionKind::Artist(id) = &artist.kind else {
                return;
            };
            let id = id.clone();
            let albums = library
                .run(async move { client.artist_albums(&id).await })
                .await;
            if let Some(albums) = albums
                && library.open_request.get() == request
            {
                library.fill(Field::ArtistAlbums, albums);
            }
        });
    }

    pub fn show_artist_album(self: &Rc<Self>, index: i32) {
        self.open_from(Field::ArtistAlbums, index);
    }

    fn open_from(self: &Rc<Self>, field: Field, index: i32) {
        let collection = usize::try_from(index)
            .ok()
            .and_then(|index| self.shelf(field).collections.borrow().get(index).cloned());
        if let Some(collection) = collection {
            let playlist = if field == Field::Playlists {
                index
            } else {
                NO_PLAYLIST
            };
            self.open(collection, playlist);
        }
    }

    fn open(self: &Rc<Self>, collection: Collection, playlist: i32) {
        let request = next(&self.open_request);
        self.tracks.borrow_mut().clear();
        self.shown.set_vec(vec![]);
        self.opened.replace(Some(collection.clone()));
        self.with_window(|window| {
            window.set_view_title(collection.title.as_str().into());
            window.set_view_subtitle("Caricamento...".into());
            window.set_view_cover(Image::default());
            window.set_filter_text("".into());
            window.set_open_playlist(playlist);
            window.set_view(View::Tracks);
        });
        let library = self.clone();
        self.spawn(async move { library.load_tracks(collection, request).await });
    }

    /// Mostra i brani pagina per pagina: i primi compaiono subito.
    async fn load_tracks(self: Rc<Self>, collection: Collection, request: u32) {
        let Some(client) = self.client() else { return };
        if let Some(url) = collection.cover.clone() {
            let library = self.clone();
            self.spawn(async move {
                if let Some(image) = library.cover(url, HEADER_COVER).await
                    && library.open_request.get() == request
                {
                    library.with_window(|window| window.set_view_cover(image));
                }
            });
        }
        let mut offset = Some(0);
        while let Some(start) = offset {
            let (client, from) = (client.clone(), collection.clone());
            let page = self
                .run(async move { client.tracks(&from, start).await })
                .await;
            if self.open_request.get() != request {
                return;
            }
            let Some(page) = page else {
                let loaded = self.tracks.borrow().len();
                return self.with_window(|window| {
                    window.set_view_subtitle(
                        format!("Caricamento interrotto a {loaded} brani").into(),
                    );
                });
            };
            offset = page.next_offset;
            let items: Vec<_> = page.tracks.iter().map(track_item).collect();
            let filter = self.filter_text();
            self.shown
                .extend(items.iter().filter(|item| matches(item, &filter)).cloned());
            self.tracks.borrow_mut().extend(items);
            let subtitle = self.subtitle(&collection, offset.is_some());
            self.with_window(|window| window.set_view_subtitle(subtitle.into()));
        }
    }

    fn subtitle(&self, collection: &Collection, loading: bool) -> String {
        let count = match self.tracks.borrow().len() {
            1 => "1 brano".to_owned(),
            n => format!("{n} brani"),
        };
        let more = if loading { ", carico gli altri..." } else { "" };
        if collection.subtitle.is_empty() {
            format!("{count}{more}")
        } else {
            format!("{}, {count}{more}", collection.subtitle)
        }
    }

    pub fn filter(&self, text: &str) {
        let filter = text.trim().to_lowercase();
        let tracks = self.tracks.borrow();
        let shown: Vec<_> = tracks
            .iter()
            .filter(|item| matches(item, &filter))
            .cloned()
            .collect();
        self.shown.set_vec(shown);
    }

    pub fn opened_url(&self) -> Option<String> {
        self.opened.borrow().as_ref().map(Collection::url)
    }

    pub fn search(self: &Rc<Self>, text: &str) {
        let request = next(&self.search_request);
        let text = text.trim().to_owned();
        // Un link si apre con Invio: cercarlo non darebbe risultati.
        if text.is_empty() || text.parse::<TrackUri>().is_ok() {
            self.found_tracks.set_vec(vec![]);
            self.fill(Field::FoundAlbums, vec![]);
            return self.with_window(|window| window.set_searching(false));
        }
        let Some(client) = self.client() else { return };
        self.with_window(|window| window.set_searching(true));
        let library = self.clone();
        self.spawn(async move {
            let delay = async {
                tokio::time::sleep(SEARCH_DELAY).await;
                Ok(())
            };
            library.run(delay).await;
            if library.search_request.get() != request {
                return;
            }
            let found = library.run(async move { client.search(&text).await }).await;
            if library.search_request.get() != request {
                return;
            }
            library.with_window(|window| window.set_searching(false));
            if let Some(found) = found {
                library
                    .found_tracks
                    .set_vec(found.tracks.iter().map(track_item).collect::<Vec<_>>());
                library.load_track_covers();
                library.fill(Field::FoundAlbums, found.albums);
            }
        });
    }

    pub fn first_result(&self) -> Option<TrackItem> {
        // Durante una ricerca i risultati sono ancora quelli del testo precedente.
        let searching = self.window.upgrade()?.get_searching();
        self.found_tracks.row_data(0).filter(|_| !searching)
    }

    /// Un brano della raccolta aperta suona nella raccolta, così dopo continua con i
    /// successivi; uno della ricerca suona da solo.
    pub fn play(self: &Rc<Self>, item: &TrackItem) {
        let index = self.tracks.borrow().iter().position(|t| t.uri == item.uri);
        let opened = self.opened.borrow().clone();
        match (index, opened, self.client()) {
            (Some(index), Some(collection), Some(client)) => {
                self.play_in(client, &collection, Some(index));
            }
            _ => {
                if let Ok(track) = item.uri.parse() {
                    self.play_alone(&track);
                }
            }
        }
    }

    pub fn play_alone(&self, track: &TrackUri) {
        if let Some(player) = self.player.get() {
            self.with_window(|window| window.set_loading(true));
            self.show_result(player.play(track));
        }
    }

    /// Riproduci o Casuale nell'intestazione della raccolta.
    pub fn play_collection(self: &Rc<Self>, shuffle: bool) {
        let (Some(player), Some(client)) = (self.player.get(), self.client()) else {
            return;
        };
        let Some(collection) = self.opened.borrow().clone() else {
            return;
        };
        self.show_result(player.set_shuffle(shuffle));
        // Con il casuale decide Spotify da quale brano partire.
        self.play_in(client, &collection, (!shuffle).then_some(0));
    }

    fn play_in(
        self: &Rc<Self>,
        client: Arc<Client>,
        collection: &Collection,
        start: Option<usize>,
    ) {
        let context = collection.context_uri();
        let tracks = self.tracks.borrow();
        let (uris, offset) = match &context {
            Some(_) => (
                vec![],
                start.and_then(|i| tracks.get(i)).map(|t| t.uri.to_string()),
            ),
            None => {
                let from = start.unwrap_or(0);
                let uris = tracks.iter().skip(from).take(SAVED_PLAY_LIMIT);
                (uris.map(|t| t.uri.to_string()).collect(), None)
            }
        };
        drop(tracks);
        self.with_window(|window| window.set_loading(true));
        let library = self.clone();
        self.spawn(async move {
            let request = async move {
                client
                    .play(DEVICE_NAME, context.as_deref(), &uris, offset.as_deref())
                    .await
            };
            if library.run(request).await.is_none() {
                library.with_window(|window| window.set_loading(false));
            }
        });
    }

    pub fn add_to_queue(&self, item: &TrackItem) {
        if let (Some(player), Ok(track)) = (self.player.get(), item.uri.parse()) {
            self.show_result(player.add_to_queue(&track));
        }
    }

    /// Il tasto "+": salva il brano in corso o lo toglie dai salvati.
    pub fn toggle_saved(self: &Rc<Self>) {
        let (Some(client), Some(window)) = (self.client(), self.window.upgrade()) else {
            return;
        };
        let (uri, saved) = (window.get_track().to_string(), !window.get_track_saved());
        let library = self.clone();
        self.spawn(async move {
            let request = {
                let uri = uri.clone();
                async move { client.set_saved(&uri, saved).await }
            };
            if library.run(request).await.is_some() {
                library.with_window(|window| {
                    if window.get_track() == uri.as_str() {
                        window.set_track_saved(saved);
                    }
                });
            }
        });
    }

    /// Crea una playlist privata con il brano in corso e quelli in coda.
    pub fn save_queue(self: &Rc<Self>, name: &str) {
        let Some(client) = self.client() else { return };
        let name = match name.trim() {
            "" => DEFAULT_PLAYLIST_NAME.to_owned(),
            name => name.to_owned(),
        };
        let current = self.window.upgrade().map(|w| w.get_track().to_string());
        // shortcut: Soloist comunica al massimo 10 brani in coda, quindi si salvano solo
        // quelli; per averne di più servirebbe `get_queue` con un limite più alto.
        let uris: Vec<String> = current
            .into_iter()
            .filter(|uri| !uri.is_empty())
            .chain(self.queue.iter().map(|row| row.uri.to_string()))
            .collect();
        let library = self.clone();
        self.spawn(async move {
            let saved = {
                let client = client.clone();
                async move { client.create_playlist(&name, &uris).await }
            };
            if library.run(saved).await.is_some()
                && let Some(playlists) = library.run(async move { client.playlists().await }).await
            {
                library.fill(Field::Playlists, playlists);
            }
        });
    }

    /// Prossimi brani, come li comunica Soloist.
    pub fn show_queue(self: &Rc<Self>, upcoming: Vec<QueueItem>, context: Option<String>) {
        let rows: Vec<_> = upcoming
            .iter()
            .map(|item| QueueRow {
                uri: item.track.as_str().into(),
                title: item.title.as_str().into(),
                artist: item.artist.as_str().into(),
                cover_url: item.cover.as_deref().unwrap_or_default().into(),
                cover: Image::default(),
                queued: item.queued,
            })
            .collect();
        let title = context.and_then(|uri| self.context_title(&uri));
        let heading = title.map_or_else(|| "Poi".to_owned(), |title| format!("Poi da {title}"));
        self.with_window(|window| window.set_queue_context(heading.into()));
        self.queue.set_vec(rows);
        for (row, item) in self.queue.iter().enumerate() {
            let library = self.clone();
            self.spawn(async move {
                let image = library.cover(item.cover_url.into(), QUEUE_COVER).await;
                if let (Some(image), Some(mut shown)) = (image, library.queue.row_data(row))
                    && shown.uri == item.uri
                {
                    shown.cover = image;
                    library.queue.set_row_data(row, shown);
                }
            });
        }
    }

    /// Nome della playlist o dell'album, se è tra quelli già caricati.
    fn context_title(&self, uri: &str) -> Option<String> {
        let opened = self.opened.borrow().clone();
        [
            &self.playlists,
            &self.albums,
            &self.found_albums,
            &self.artists,
            &self.artist_albums,
        ]
        .iter()
        .flat_map(|shelf| shelf.collections.borrow().clone())
        .chain(opened)
        .find(|collection| collection.context_uri().as_deref() == Some(uri))
        .map(|collection| collection.title)
    }

    fn show_result(&self, result: Result<(), player_core::PlayerError>) {
        if let Err(e) = result {
            self.with_window(|window| window.set_loading(false));
            self.show_error(&e.to_string());
        }
    }

    /// Mostra titolo, artista e copertina del brano in corso.
    pub fn show_playing(self: &Rc<Self>, track: &TrackUri) {
        let known = self
            .shown
            .iter()
            .chain(self.found_tracks.iter())
            .chain(self.tracks.borrow().iter().cloned())
            .find(|item| item.uri == track.as_str());
        self.with_window(|window| {
            window.set_track_title(Default::default());
            window.set_track_artist(Default::default());
            window.set_track_cover(Image::default());
            window.set_track_saved(false);
        });
        let (library, id) = (self.clone(), track.id().to_owned());
        let uri = track.as_str().to_owned();
        if let Some(client) = self.client() {
            let (library, uri) = (self.clone(), uri.clone());
            self.spawn(async move {
                let check = {
                    let uri = uri.clone();
                    async move { client.is_saved(&uri).await }
                };
                if let Some(saved) = library.run(check).await {
                    library.with_window(|window| {
                        if window.get_track() == uri.as_str() {
                            window.set_track_saved(saved);
                        }
                    });
                }
            });
        }
        self.spawn(async move {
            let item = match (known, library.client()) {
                (Some(item), _) => item,
                (None, Some(client)) => {
                    let track = library.run(async move { client.track(&id).await }).await;
                    let Some(track) = track.flatten() else { return };
                    track_item(&track)
                }
                (None, None) => return,
            };
            let playing = || {
                let window = library.window.upgrade();
                window.filter(|window| window.get_track() == uri)
            };
            let Some(window) = playing() else { return };
            library
                .media
                .show_track(&item.title, &item.artist, &item.cover_url);
            window.set_track_title(item.title);
            window.set_track_artist(item.artist);
            drop(window);
            if let Some(image) = library.cover(item.cover_url.into(), PLAYER_COVER).await
                && let Some(window) = playing()
            {
                window.set_track_cover(image);
            }
        });
    }

    fn shelf(&self, field: Field) -> &Shelf {
        match field {
            Field::Playlists => &self.playlists,
            Field::Albums => &self.albums,
            Field::FoundAlbums => &self.found_albums,
            Field::Artists => &self.artists,
            Field::ArtistAlbums => &self.artist_albums,
            Field::Grid => &self.grid,
        }
    }

    fn fill(self: &Rc<Self>, field: Field, collections: Vec<Collection>) {
        let shelf = self.shelf(field);
        let items = collections.iter().map(|collection| CollectionItem {
            title: collection.title.as_str().into(),
            subtitle: collection.subtitle.as_str().into(),
            cover: Image::default(),
        });
        shelf.items.set_vec(items.collect::<Vec<_>>());
        for (row, collection) in collections.iter().enumerate() {
            let (Some(url), kind) = (collection.cover.clone(), collection.kind.clone()) else {
                continue;
            };
            let library = self.clone();
            self.spawn(async move {
                let shelf = library.shelf(field);
                let image = library.cover(url, shelf.cover_size).await;
                // Nel frattempo l'elenco può essere cambiato.
                let same = shelf.collections.borrow().get(row).map(|c| &c.kind) == Some(&kind);
                if let (true, Some(image), Some(mut item)) =
                    (same, image, shelf.items.row_data(row))
                {
                    item.cover = image;
                    shelf.items.set_row_data(row, item);
                }
            });
        }
        if self.grid_source.get() == Some(field) {
            self.fill(Field::Grid, collections.clone());
        }
        shelf.collections.replace(collections);
    }

    fn load_track_covers(self: &Rc<Self>) {
        for (row, track) in self.found_tracks.iter().enumerate() {
            let library = self.clone();
            self.spawn(async move {
                let image = library.cover(track.cover_url.into(), RESULT_COVER).await;
                if let (Some(image), Some(mut item)) = (image, library.found_tracks.row_data(row))
                    && item.uri == track.uri
                {
                    item.cover = image;
                    library.found_tracks.set_row_data(row, item);
                }
            });
        }
    }

    /// `size` è in pixel logici; su schermi ad alta densità la copertina è più grande.
    async fn cover(&self, url: String, size: f32) -> Option<Image> {
        if url.is_empty() {
            return None;
        }
        let scale = self.window.upgrade()?.window().scale_factor();
        let pixels = (size * scale).ceil() as u32;
        let result = self
            .runtime
            .spawn(self.covers.clone().get(url, pixels))
            .await
            .ok()?;
        match result {
            Ok(pixels) => Some(Image::from_rgba8(pixels as Pixels)),
            Err(e) => {
                log::warn!("copertina non caricata: {e:#}");
                None
            }
        }
    }

    /// Esegue una richiesta su tokio. Se fallisce mostra l'errore e restituisce `None`.
    async fn run<T: Send + 'static>(
        &self,
        request: impl Future<Output = Result<T, Error>> + Send + 'static,
    ) -> Option<T> {
        // L'attesa fallisce solo se l'app si sta chiudendo o la richiesta è in panic.
        match self.runtime.spawn(request).await.ok()? {
            Ok(value) => Some(value),
            Err(e) => {
                if matches!(e, Error::LoginExpired) {
                    self.client.take();
                    self.set_state(LibraryState::Unlinked);
                }
                self.show_error(&e.to_string());
                None
            }
        }
    }

    fn spawn(&self, task: impl Future<Output = ()> + 'static) {
        // Fallisce solo se la finestra è già chiusa.
        let _ = slint::spawn_local(task);
    }

    fn client(&self) -> Option<Arc<Client>> {
        self.client.borrow().clone()
    }

    /// La variabile d'ambiente ha la precedenza, utile per prove con un'altra app.
    fn client_id(&self) -> Result<String, Error> {
        let id = std::env::var("OXIDE_CLIENT_ID").unwrap_or_else(|_| {
            Config::load(&self.paths)
                .map(|config| config.client_id)
                .unwrap_or_default()
        });
        spotify_api::check_client_id(&id).map(str::to_owned)
    }

    fn token_file(&self) -> PathBuf {
        self.paths.config_dir.join("web-api-token.json")
    }

    fn filter_text(&self) -> String {
        self.window
            .upgrade()
            .map(|window| window.get_filter_text().trim().to_lowercase())
            .unwrap_or_default()
    }

    fn set_state(&self, state: LibraryState) {
        self.with_window(|window| window.set_library(state));
    }

    fn show_error(&self, error: &str) {
        let error = sentence(error);
        self.with_window(|window| window.set_error(error.into()));
    }

    fn with_window(&self, change: impl FnOnce(&MainWindow)) {
        if let Some(window) = self.window.upgrade() {
            change(&window);
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Field {
    Playlists,
    Albums,
    FoundAlbums,
    Artists,
    ArtistAlbums,
    Grid,
}

fn next(counter: &Cell<u32>) -> u32 {
    counter.set(counter.get().wrapping_add(1));
    counter.get()
}

fn track_item(track: &Track) -> TrackItem {
    TrackItem {
        uri: track.uri.as_str().into(),
        title: track.title.as_str().into(),
        artist: track.artist.as_str().into(),
        album: track.album.as_str().into(),
        duration: clock(track.duration).into(),
        cover_url: track.cover.as_deref().unwrap_or_default().into(),
        cover: Image::default(),
    }
}

/// `filter` deve essere già in minuscolo.
fn matches(item: &TrackItem, filter: &str) -> bool {
    filter.is_empty()
        || [&item.title, &item.artist, &item.album]
            .iter()
            .any(|text| text.to_lowercase().contains(filter))
}

/// Per convenzione Rust gli errori iniziano in minuscolo; a schermo no.
fn sentence(error: &str) -> String {
    let mut chars = error.chars();
    chars
        .next()
        .into_iter()
        .flat_map(char::to_uppercase)
        .chain(chars)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filter_looks_at_title_artist_and_album() {
        let item = TrackItem {
            title: "Perché No".into(),
            artist: "Lia".into(),
            album: "Mappe".into(),
            ..Default::default()
        };
        for filter in ["", "perché", "lia", "map"] {
            assert!(matches(&item, filter), "{filter}");
        }
        assert!(!matches(&item, "altro"));
    }
}
