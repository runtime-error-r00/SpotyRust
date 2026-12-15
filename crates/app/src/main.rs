// Su Windows, in release, evita la finestra della console dietro l'app.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod backend;
mod config;
mod connector;
mod covers;
mod library;
mod media;
mod shortcuts;
#[cfg(windows)]
mod taskbar;

/// Codice generato da Slint: i nostri lint non si applicano.
mod ui {
    #![allow(clippy::unwrap_used)]
    slint::include_modules!();
}

use std::{cell::Cell, ffi::OsString, rc::Rc, time::Duration};

use player_core::{EventReceiver, PlayerError, PlayerEvent, Repeat};
use slint::ComponentHandle;

use config::Paths;
use connector::{Connector, SharedPlayer};
use covers::Covers;
use library::Library;
use ui::{MainWindow, RepeatMode};

const DOWNLOAD_PAGE: &str =
    "https://developer.spotify.com/documentation/soloist/reference/downloads-and-updates";
const API_KEY_PAGE: &str = "https://developer.spotify.com/dashboard/soloist";

const DASHBOARD_PAGE: &str = "https://developer.spotify.com/dashboard";
/// Da registrare nella dashboard. Con PKCE la porta può essere un'altra.
const REDIRECT_URI: &str = "http://127.0.0.1:8000/callback";

/// Quanto aspettare, alla chiusura, che i task in corso si fermino.
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(1);

const MEDIA_RETRY: Duration = Duration::from_millis(200);
const MEDIA_TRIES: u32 = 10;
const MINI_WIDTH: f32 = 380.0;
const MINI_HEIGHT: f32 = 71.0;

fn main() -> anyhow::Result<()> {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("off"))
        // Questi crate scrivono il token di accesso nei log.
        .filter_module("rspotify", log::LevelFilter::Warn)
        .filter_module("rspotify_http", log::LevelFilter::Warn)
        .init();

    let paths = Paths::create()?;
    // La UI occupa il thread principale: rete e audio girano su questi thread.
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()?;

    let window = MainWindow::new()?;
    // Un file illeggibile non va sovrascritto: lo segnala già il connettore.
    let loaded = config::Config::load(&paths).ok();
    let loaded_ok = loaded.is_some();
    let config = loaded.unwrap_or_default();
    window
        .global::<ui::Keys>()
        .set_map(shortcuts::resolve(&config.shortcuts));
    window.set_config_file(paths.config_file().display().to_string().into());
    window.set_grid(!config.list_view);
    if let Some([title, artist]) = config::columns(config.columns) {
        window.set_title_column(title);
        window.set_artist_column(artist);
    }
    // Scrive i tasti predefiniti nel file, così l'utente trova cosa cambiare.
    let written = std::fs::read_to_string(paths.config_file())
        .is_ok_and(|text| text.contains("\"shortcuts\""));
    if loaded_ok
        && !written
        && let Err(e) = config.save(&paths)
    {
        log::warn!("{e:#}");
    }
    let player = SharedPlayer::default();
    let (event_tx, event_rx) = player_core::event_channel();
    let covers = Covers::new(paths.covers.clone())?;
    runtime.spawn_blocking({
        let covers = covers.clone();
        move || covers.trim_disk()
    });
    let library = Library::new(
        &window,
        runtime.handle().clone(),
        paths.clone(),
        covers,
        player.clone(),
    );
    // Durata del brano in corso: serve a trasformare un clic sulla barra in posizione.
    let duration = Rc::new(Cell::new(Duration::ZERO));
    slint::spawn_local(library.clone().start())?;
    slint::spawn_local(show_events(
        event_rx,
        library.clone(),
        duration.clone(),
        window.as_weak(),
    ))?;

    let connector = Connector {
        paths: paths.clone(),
        events: event_tx,
        player: player.clone(),
        window: window.as_weak(),
    };
    runtime.spawn(connector.clone().start());

    window.set_soloist_dir(paths.soloist_dir.display().to_string().into());
    window.on_open_download_page(opener(&window, DOWNLOAD_PAGE.into()));
    window.on_open_key_page(opener(&window, API_KEY_PAGE.into()));
    window.on_open_soloist_dir(opener(&window, paths.soloist_dir.clone().into()));
    window.on_use_soloist({
        let handle = runtime.handle().clone();
        move |key| {
            handle.spawn(connector.clone().use_soloist(key.into()));
        }
    });
    window.set_redirect_uri(REDIRECT_URI.into());
    window.on_open_dashboard(opener(&window, DASHBOARD_PAGE.into()));
    connect_library(&window, &library);
    window.on_toggle_grid({
        let (window, library, paths) = (window.as_weak(), library.clone(), paths.clone());
        move || {
            let Some(window) = window.upgrade() else {
                return;
            };
            let grid = !window.get_grid();
            window.set_grid(grid);
            library.update_grid();
            save_setting(&paths, |config| config.list_view = !grid);
        }
    });
    window.on_columns_changed({
        let (window, paths) = (window.as_weak(), paths.clone());
        move || {
            if let Some(window) = window.upgrade() {
                let columns = [window.get_title_column(), window.get_artist_column()];
                save_setting(&paths, |config| config.columns = Some(columns));
            }
        }
    });
    connect_player(&window, &library, &player, duration);
    connect_mini_player(&window);
    attach_media(window.as_weak(), library.clone(), 0);

    window.run()?;
    // Ferma anche Soloist se stava ancora aspettando l'abbinamento. L'accesso alla
    // Web API nel browser non si può interrompere: da qui il tempo massimo.
    runtime.shutdown_timeout(SHUTDOWN_TIMEOUT);
    Ok(())
}

/// La finestra del sistema nasce qualche istante dopo l'avvio del ciclo di eventi.
fn attach_media(window: slint::Weak<MainWindow>, library: Rc<Library>, tries: u32) {
    slint::Timer::single_shot(MEDIA_RETRY, move || {
        let Some(strong) = window.upgrade() else {
            return;
        };
        match library.media.attach(&strong) {
            Ok(()) => {}
            Err(e) if tries >= MEDIA_TRIES => log::warn!("tasti multimediali non disponibili: {e}"),
            Err(_) => attach_media(window, library, tries + 1),
        }
    });
}

/// Rimpicciolisce la finestra e la riporta com'era, anche se era ingrandita.
fn connect_mini_player(window: &MainWindow) {
    let weak = window.as_weak();
    let normal = Cell::new(None);
    window.on_toggle_mini(move || {
        let Some(window) = weak.upgrade() else {
            return;
        };
        let os = window.window();
        let mini = !window.get_mini();
        // Prima i limiti di dimensione, poi la dimensione.
        window.set_mini(mini);
        if mini {
            normal.set(Some((os.size(), os.is_maximized())));
            os.set_maximized(false);
            os.set_size(slint::LogicalSize::new(MINI_WIDTH, MINI_HEIGHT));
        } else if let Some((size, maximized)) = normal.take() {
            os.set_size(size);
            os.set_maximized(maximized);
        }
    });
}

/// Un file illeggibile resta com'è: la scelta vale solo fino alla chiusura.
fn save_setting(paths: &config::Paths, change: impl FnOnce(&mut config::Config)) {
    let saved = config::Config::load(paths).and_then(|mut config| {
        change(&mut config);
        config.save(paths)
    });
    if let Err(e) = saved {
        log::warn!("{e:#}");
    }
}

/// Azione di un pulsante che apre una pagina o una cartella.
fn opener(window: &MainWindow, target: OsString) -> impl Fn() + use<> + 'static {
    let window = window.as_weak();
    move || {
        if let Err(e) = open::that_detached(&target)
            && let Some(window) = window.upgrade()
        {
            window.set_error(format!("{}: {e}", target.display()).into());
        }
    }
}

fn connect_library(window: &MainWindow, library: &Rc<Library>) {
    window.on_connect_library({
        let library = library.clone();
        move |client_id| {
            // Fallisce solo se la finestra è già chiusa.
            let _ = slint::spawn_local(library.clone().connect(client_id));
        }
    });
    window.on_show_saved({
        let library = library.clone();
        move || library.show_saved()
    });
    window.on_show_albums({
        let library = library.clone();
        move || library.show_albums()
    });
    window.on_show_playlist({
        let library = library.clone();
        move |index| library.show_playlist(index)
    });
    window.on_show_album({
        let library = library.clone();
        move |index| library.show_album(index)
    });
    window.on_view_changed({
        let library = library.clone();
        move || library.update_grid()
    });
    window.on_show_artists({
        let library = library.clone();
        move || library.show_artists()
    });
    window.on_show_artist({
        let library = library.clone();
        move |index| library.show_artist(index)
    });
    window.on_show_artist_album({
        let library = library.clone();
        move |index| library.show_artist_album(index)
    });
    window.on_show_found_album({
        let library = library.clone();
        move |index| library.show_found_album(index)
    });
    window.on_filter({
        let library = library.clone();
        move |text| library.filter(&text)
    });
    window.on_search({
        let library = library.clone();
        move |text| library.search(&text)
    });
    window.on_open_in_spotify({
        let (library, window) = (library.clone(), window.as_weak());
        move || {
            if let (Some(url), Some(window)) = (library.opened_url(), window.upgrade()) {
                opener(&window, url.into())();
            }
        }
    });
}

fn connect_player(
    window: &MainWindow,
    library: &Rc<Library>,
    player: &SharedPlayer,
    duration: Rc<Cell<Duration>>,
) {
    window.on_play({
        let library = library.clone();
        move |item| library.play(&item)
    });
    // Invio nella ricerca: suona il link incollato, altrimenti il primo risultato.
    window.on_search_accepted({
        let library = library.clone();
        move |text| match text.parse() {
            Ok(track) => library.play_alone(&track),
            Err(_) => {
                if let Some(item) = library.first_result() {
                    library.play(&item);
                }
            }
        }
    });
    window.on_play_collection({
        let library = library.clone();
        move |shuffle| library.play_collection(shuffle)
    });
    window.on_add_to_queue({
        let library = library.clone();
        move |item| library.add_to_queue(&item)
    });
    window.on_toggle_saved({
        let library = library.clone();
        move || library.toggle_saved()
    });
    window.on_save_queue({
        let library = library.clone();
        move |name| library.save_queue(&name)
    });

    // Ogni comando sotto cambia lo stato solo quando arriva l'evento: si vede quello reale.
    let command = |action: fn(&MainWindow, &dyn player_core::Player) -> Result<(), PlayerError>| {
        let (window, player) = (window.as_weak(), player.clone());
        move || {
            if let (Some(window), Some(player)) = (window.upgrade(), player.get()) {
                show_result(&window, action(&window, player.as_ref()));
            }
        }
    };
    window.on_toggle_play(command(|window, player| {
        if window.get_playing() {
            player.pause()
        } else {
            player.resume()
        }
    }));
    window.on_next(command(|_, player| player.next()));
    window.on_play_here(command(|_, player| player.play_here()));
    window.on_previous(command(|_, player| player.previous()));
    window.on_toggle_shuffle(command(|window, player| {
        player.set_shuffle(!window.get_shuffle())
    }));
    window.on_cycle_repeat(command(|window, player| {
        player.set_repeat(match window.get_repeat() {
            RepeatMode::Off => Repeat::Context,
            RepeatMode::Context => Repeat::Track,
            RepeatMode::Track => Repeat::Off,
        })
    }));
    window.on_seek({
        let (window, player) = (window.as_weak(), player.clone());
        move |fraction| {
            if let (Some(window), Some(player)) = (window.upgrade(), player.get()) {
                let position = duration.get().mul_f32(fraction.clamp(0.0, 1.0));
                show_result(&window, player.seek(position));
            }
        }
    });
    window.on_set_volume({
        let (window, player) = (window.as_weak(), player.clone());
        move |volume| {
            if let (Some(window), Some(player)) = (window.upgrade(), player.get()) {
                let volume = (volume.clamp(0.0, 1.0) * f32::from(u16::MAX)).round() as u16;
                show_result(&window, player.set_volume(volume));
            }
        }
    });
}

fn show_result(window: &MainWindow, result: Result<(), PlayerError>) {
    match result {
        Ok(()) => window.set_error("".into()),
        Err(e) => {
            window.set_loading(false);
            window.set_error(e.to_string().into());
        }
    }
}

/// Riceve gli eventi del player sul thread della UI, senza bloccarlo.
async fn show_events(
    mut events: EventReceiver,
    library: Rc<Library>,
    current: Rc<Cell<Duration>>,
    window: slint::Weak<MainWindow>,
) {
    let mut duration = Duration::ZERO;
    while let Some(event) = events.recv().await {
        let Some(window) = window.upgrade() else {
            return;
        };
        match event {
            PlayerEvent::TrackStarted {
                track, duration: d, ..
            } => {
                duration = d;
                current.set(d);
                window.set_track(track.as_str().into());
                window.set_duration(clock(duration).into());
                set_position(&window, Duration::ZERO, duration);
                set_playback(&window, true);
                library.media.show_playback(Some(true));
                library.show_playing(&track);
            }
            PlayerEvent::Resumed { position } => {
                set_position(&window, position, duration);
                set_playback(&window, true);
                library.media.show_playback(Some(true));
            }
            PlayerEvent::Paused { position } => {
                set_position(&window, position, duration);
                set_playback(&window, false);
                library.media.show_playback(Some(false));
            }
            PlayerEvent::Position { position } => set_position(&window, position, duration),
            PlayerEvent::Settings {
                volume,
                shuffle,
                repeat,
            } => {
                window.set_volume(f32::from(volume) / f32::from(u16::MAX));
                window.set_shuffle(shuffle);
                window.set_repeat(match repeat {
                    Repeat::Off => RepeatMode::Off,
                    Repeat::Context => RepeatMode::Context,
                    Repeat::Track => RepeatMode::Track,
                });
            }
            PlayerEvent::Queue { upcoming, context } => library.show_queue(upcoming, context),
            PlayerEvent::Device { here } => window.set_elsewhere(!here),
            PlayerEvent::TrackEnded { .. } => {
                library.media.show_playback(None);
                window.set_loaded(false);
                window.set_playing(false);
            }
            // Se l'errore ha fermato un brano, è già arrivato anche `TrackEnded`.
            PlayerEvent::Error { message, .. } => {
                window.set_loading(false);
                window.set_error(message.into());
            }
        }
    }
}

fn set_position(window: &MainWindow, position: Duration, duration: Duration) {
    window.set_position(clock(position).into());
    let progress = if duration.is_zero() {
        0.0
    } else {
        position.div_duration_f32(duration).min(1.0)
    };
    window.set_progress(progress);
}

fn set_playback(window: &MainWindow, playing: bool) {
    window.set_loading(false);
    window.set_loaded(true);
    window.set_playing(playing);
}

/// `m:ss`
fn clock(d: Duration) -> String {
    let secs = d.as_secs();
    format!("{}:{:02}", secs / 60, secs % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clock_pads_seconds() {
        assert_eq!(clock(Duration::from_millis(5_900)), "0:05");
        assert_eq!(clock(Duration::from_secs(754)), "12:34");
    }
}
