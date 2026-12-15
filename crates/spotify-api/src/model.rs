//! Dati mostrati dall'app e loro lettura dal JSON di Spotify.

use std::time::Duration;

use serde::Deserialize;

/// Larghezza minima delle copertine richieste: basta per la più grande che
/// mostriamo (104 px) anche su schermi ad alta densità.
const COVER_WIDTH: u32 = 160;

#[derive(Debug, Clone, PartialEq)]
pub struct Track {
    pub uri: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration: Duration,
    pub cover: Option<String>,
}

/// Un insieme di brani da aprire.
#[derive(Debug, Clone, PartialEq)]
pub struct Collection {
    pub kind: CollectionKind,
    pub title: String,
    /// Artista dell'album o autore della playlist; vuoto per un artista.
    pub subtitle: String,
    pub cover: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum CollectionKind {
    Saved,
    Album(String),
    Playlist(String),
    /// Si apre come elenco di album, non di brani.
    Artist(String),
}

impl Collection {
    pub fn saved_tracks() -> Self {
        Self {
            kind: CollectionKind::Saved,
            title: "Brani salvati".to_owned(),
            subtitle: String::new(),
            cover: None,
        }
    }

    /// URI da riprodurre come contesto; i brani salvati non ne hanno uno.
    pub fn context_uri(&self) -> Option<String> {
        match &self.kind {
            CollectionKind::Saved => None,
            CollectionKind::Album(id) => Some(format!("spotify:album:{id}")),
            CollectionKind::Playlist(id) => Some(format!("spotify:playlist:{id}")),
            CollectionKind::Artist(id) => Some(format!("spotify:artist:{id}")),
        }
    }

    /// Pagina su Spotify, richiesta dalle sue regole di attribuzione.
    pub fn url(&self) -> String {
        match &self.kind {
            CollectionKind::Saved => "https://open.spotify.com/collection/tracks".to_owned(),
            CollectionKind::Album(id) => format!("https://open.spotify.com/album/{id}"),
            CollectionKind::Playlist(id) => format!("https://open.spotify.com/playlist/{id}"),
            CollectionKind::Artist(id) => format!("https://open.spotify.com/artist/{id}"),
        }
    }
}

#[derive(Debug, PartialEq)]
pub struct TrackPage {
    pub tracks: Vec<Track>,
    /// Da passare alla richiesta successiva; `None` se era l'ultima pagina.
    pub next_offset: Option<u32>,
}

#[derive(Debug, PartialEq)]
pub struct Found {
    pub tracks: Vec<Track>,
    pub albums: Vec<Collection>,
}

/// Spotify può restituire `null` al posto di elementi non più disponibili.
#[derive(Deserialize)]
pub struct Page<T> {
    pub items: Vec<Option<T>>,
    pub next: Option<String>,
}

/// Gli artisti seguiti si scorrono con un cursore invece che con `offset`.
#[derive(Deserialize)]
pub struct Followed {
    pub artists: CursorPage<RawArtist>,
}

#[derive(Deserialize)]
pub struct CursorPage<T> {
    pub items: Vec<Option<T>>,
    pub next: Option<String>,
    pub cursors: Option<Cursors>,
}

#[derive(Deserialize)]
pub struct Cursors {
    pub after: Option<String>,
}

#[derive(Deserialize)]
pub struct RawArtist {
    id: String,
    name: String,
    images: Option<Vec<Image>>,
}

#[derive(Deserialize)]
pub struct Devices {
    devices: Vec<Device>,
}

#[derive(Deserialize)]
struct Device {
    id: Option<String>,
    name: String,
}

impl Devices {
    pub fn id_of(&self, name: &str) -> Option<&str> {
        self.devices
            .iter()
            .find(|device| device.name == name)?
            .id
            .as_deref()
    }
}

#[derive(Deserialize)]
struct Named {
    name: String,
}

#[derive(Deserialize)]
struct Image {
    url: String,
    width: Option<u32>,
}

#[derive(Deserialize)]
pub struct RawAlbum {
    id: Option<String>,
    name: String,
    artists: Option<Vec<Named>>,
    images: Option<Vec<Image>>,
}

#[derive(Deserialize)]
pub struct RawTrack {
    uri: String,
    name: String,
    duration_ms: u64,
    artists: Option<Vec<Named>>,
    album: Option<RawAlbum>,
}

#[derive(Deserialize)]
pub struct SavedAlbum {
    album: RawAlbum,
}

#[derive(Deserialize)]
pub struct RawPlaylist {
    id: String,
    name: String,
    images: Option<Vec<Image>>,
    owner: Option<Owner>,
}

#[derive(Deserialize)]
struct Owner {
    display_name: Option<String>,
}

/// Elemento di una playlist o dei brani salvati.
#[derive(Deserialize)]
pub struct TrackEntry {
    item: Option<RawTrack>,
    /// Nome precedente di `item`, ancora usato dai brani salvati.
    track: Option<RawTrack>,
}

#[derive(Deserialize)]
pub struct RawFound {
    tracks: Option<Page<RawTrack>>,
    albums: Option<Page<RawAlbum>>,
}

pub fn track(raw: RawTrack) -> Option<Track> {
    // Esclude podcast e file locali, che l'app non può suonare.
    if !raw.uri.starts_with("spotify:track:") {
        return None;
    }
    let (album, cover) = match raw.album {
        Some(album) => (album.name, cover(album.images)),
        None => (String::new(), None),
    };
    Some(Track {
        uri: raw.uri,
        title: raw.name,
        artist: names(raw.artists),
        album,
        duration: Duration::from_millis(raw.duration_ms),
        cover,
    })
}

pub fn entries(page: Page<TrackEntry>) -> Page<RawTrack> {
    Page {
        items: page
            .items
            .into_iter()
            .flatten()
            .map(|entry| entry.item.or(entry.track))
            .collect(),
        next: page.next,
    }
}

pub fn track_page(page: Page<RawTrack>, collection: &Collection, next_offset: u32) -> TrackPage {
    let mut tracks: Vec<_> = page.items.into_iter().flatten().filter_map(track).collect();
    if let CollectionKind::Album(_) = collection.kind {
        // Le tracce di un album non ripetono i dati dell'album.
        for track in &mut tracks {
            track.album.clone_from(&collection.title);
            track.cover.clone_from(&collection.cover);
        }
    }
    TrackPage {
        tracks,
        next_offset: page.next.map(|_| next_offset),
    }
}

pub fn playlist(raw: RawPlaylist) -> Option<Collection> {
    Some(Collection {
        kind: CollectionKind::Playlist(raw.id),
        title: raw.name,
        subtitle: raw
            .owner
            .and_then(|owner| owner.display_name)
            .unwrap_or_default(),
        cover: cover(raw.images),
    })
}

pub fn artist(raw: RawArtist) -> Option<Collection> {
    Some(Collection {
        kind: CollectionKind::Artist(raw.id),
        title: raw.name,
        subtitle: String::new(),
        cover: cover(raw.images),
    })
}

pub fn saved_album(raw: SavedAlbum) -> Option<Collection> {
    album(raw.album)
}

pub fn album(raw: RawAlbum) -> Option<Collection> {
    Some(Collection {
        kind: CollectionKind::Album(raw.id?),
        title: raw.name,
        subtitle: names(raw.artists),
        cover: cover(raw.images),
    })
}

pub fn found(raw: RawFound) -> Found {
    fn items<T>(page: Option<Page<T>>) -> impl Iterator<Item = T> {
        page.into_iter().flat_map(|page| page.items).flatten()
    }
    Found {
        tracks: items(raw.tracks).filter_map(track).collect(),
        albums: items(raw.albums).filter_map(album).collect(),
    }
}

fn names(artists: Option<Vec<Named>>) -> String {
    let names: Vec<_> = artists
        .unwrap_or_default()
        .into_iter()
        .map(|artist| artist.name)
        .collect();
    names.join(", ")
}

/// La più piccola tra quelle abbastanza grandi, altrimenti la prima: Spotify le
/// ordina dalla più grande e per le immagini caricate dagli utenti omette la misura.
fn cover(images: Option<Vec<Image>>) -> Option<String> {
    let images = images?;
    images
        .iter()
        .filter(|image| image.width.is_some_and(|width| width >= COVER_WIDTH))
        .min_by_key(|image| image.width)
        .or(images.first())
        .map(|image| image.url.clone())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn raw_track(uri: &str) -> serde_json::Value {
        json!({"uri": uri, "name": "Titolo", "duration_ms": 61000,
            "artists": [{"name": "A"}, {"name": "B"}],
            "album": {"id": "x", "name": "Album", "images": [
                {"url": "grande", "width": 640}, {"url": "media", "width": 300},
                {"url": "piccola", "width": 64}]}})
    }

    fn page(json: serde_json::Value, kind: CollectionKind) -> TrackPage {
        let collection = Collection {
            kind,
            title: "Raccolta".to_owned(),
            subtitle: String::new(),
            cover: Some("copertina".to_owned()),
        };
        let raw = match collection.kind {
            CollectionKind::Album(_) => serde_json::from_value(json).unwrap(),
            _ => entries(serde_json::from_value(json).unwrap()),
        };
        track_page(raw, &collection, 100)
    }

    #[test]
    fn playlist_keeps_only_playable_tracks() {
        let page = page(
            json!({"next": "altra pagina", "items": [
                {"item": raw_track("spotify:track:1")},
                {"track": raw_track("spotify:track:2")},
                {"item": raw_track("spotify:local:3")},
                {"item": {"uri": "spotify:episode:4", "name": "Podcast", "duration_ms": 1}},
                {"item": null},
                null,
            ]}),
            CollectionKind::Playlist("p".to_owned()),
        );
        let uris: Vec<_> = page.tracks.iter().map(|track| &*track.uri).collect();
        assert_eq!(uris, ["spotify:track:1", "spotify:track:2"]);
        assert_eq!(page.next_offset, Some(100));
        let track = &page.tracks[0];
        assert_eq!((&*track.artist, &*track.album), ("A, B", "Album"));
        assert_eq!(track.cover.as_deref(), Some("media"));
    }

    #[test]
    fn album_tracks_inherit_title_and_cover() {
        let page = page(
            json!({"next": null, "items": [
                {"uri": "spotify:track:1", "name": "Uno", "duration_ms": 1, "artists": []}]}),
            CollectionKind::Album("a".to_owned()),
        );
        assert_eq!(page.next_offset, None);
        assert_eq!(page.tracks[0].album, "Raccolta");
        assert_eq!(page.tracks[0].cover.as_deref(), Some("copertina"));
    }

    #[test]
    fn finds_our_device_by_name() {
        let devices: Devices = serde_json::from_value(json!({"devices": [
            {"id": "1", "name": "Telefono", "is_active": true},
            {"id": null, "name": "Limitato"},
            {"id": "2", "name": "Oxide"}]}))
        .unwrap();
        assert_eq!(devices.id_of("Oxide"), Some("2"));
        assert_eq!(devices.id_of("Limitato"), None);
        assert_eq!(devices.id_of("Altro"), None);
    }

    #[test]
    fn empty_pages_are_valid() {
        for kind in [CollectionKind::Saved, CollectionKind::Album("a".to_owned())] {
            let page = page(json!({"next": null, "items": []}), kind);
            assert!(page.tracks.is_empty());
        }
    }

    #[test]
    fn playlists_without_details_are_kept() {
        let raw =
            json!({"id": "p", "name": "Mia", "images": null, "owner": {"display_name": null}});
        let playlist = playlist(serde_json::from_value(raw).unwrap()).unwrap();
        assert_eq!(playlist.title, "Mia");
        assert_eq!(playlist.cover, None);
    }

    #[test]
    fn search_skips_missing_results() {
        let found = found(
            serde_json::from_value(json!({
                "tracks": {"next": null, "items": [null, raw_track("spotify:track:1")]},
                "albums": {"next": null, "items": [
                    {"id": "a", "name": "Album", "artists": [{"name": "A"}],
                     "images": [{"url": "unica", "width": null}]}]}
            }))
            .unwrap(),
        );
        assert_eq!(found.tracks.len(), 1);
        assert_eq!(found.albums[0].cover.as_deref(), Some("unica"));
        assert_eq!(found.albums[0].url(), "https://open.spotify.com/album/a");
    }

    #[test]
    fn reads_followed_artists_and_their_cursor() {
        let followed: Followed = serde_json::from_value(json!({"artists": {
            "items": [{"id": "a1", "name": "Artista", "images": [{"url": "foto", "width": 640}]}, null],
            "next": "https://api.spotify.com/v1/me/following?type=artist&after=a1",
            "cursors": {"after": "a1"}}}))
        .unwrap();
        let after = followed
            .artists
            .cursors
            .as_ref()
            .and_then(|c| c.after.clone());
        assert_eq!(after.as_deref(), Some("a1"));
        let artists: Vec<_> = followed
            .artists
            .items
            .into_iter()
            .flatten()
            .filter_map(artist)
            .collect();
        assert_eq!(artists.len(), 1);
        assert_eq!(
            artists[0].context_uri().as_deref(),
            Some("spotify:artist:a1")
        );
        assert_eq!(artists[0].url(), "https://open.spotify.com/artist/a1");
    }
}
