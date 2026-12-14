// Su Windows, in release, evita la finestra della console dietro l'app.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod backend;
mod config;
mod connector;
mod covers;
mod library;

/// Codice generato da Slint: i nostri lint non si applicano.
mod ui {
    #![allow(clippy::unwrap_used)]
    slint::include_modules!();
}

use std::{ffi::OsString, rc::Rc, time::Duration};

use player_core::{EventReceiver, PlayerError, PlayerEvent, TrackUri};
use slint::ComponentHandle;

use config::Paths;
use connector::{Connector, SharedPlayer};
use covers::Covers;
use library::Library;
use ui::MainWindow;

const DOWNLOAD_PAGE: &str =
    "https://developer.spotify.com/documentation/soloist/reference/downloads-and-updates";
const API_KEY_PAGE: &str = "https://developer.spotify.com/dashboard/soloist";

const DASHBOARD_PAGE: &str = "https://developer.spotify.com/dashboard";
/// Da registrare nella dashboard. Con PKCE la porta può essere un'altra.
const REDIRECT_URI: &str = "http://127.0.0.1:8000/callback";

/// Quanto aspettare, alla chiusura, che i task in corso si fermino.
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(1);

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
    let player = SharedPlayer::default();
    let (event_tx, event_rx) = player_core::event_channel();
    let covers = Covers::new(paths.covers.clone())?;
    runtime.spawn_blocking({
        let covers = covers.clone();
        move || covers.trim_disk()
    });
    let library = Library::new(&window, runtime.handle().clone(), paths.clone(), covers);
    slint::spawn_local(library.clone().start())?;
    slint::spawn_local(show_events(event_rx, library.clone(), window.as_weak()))?;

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
    window.on_open_soloist_dir(opener(&window, paths.soloist_dir.into()));
    window.on_use_soloist({
        let (handle, connector) = (runtime.handle().clone(), connector.clone());
        move |key| {
            handle.spawn(connector.clone().use_soloist(key.into()));
        }
    });
    window.on_use_librespot({
        let handle = runtime.handle().clone();
        move || {
            handle.spawn(connector.clone().use_librespot());
        }
    });
    window.set_redirect_uri(REDIRECT_URI.into());
    window.on_open_dashboard(opener(&window, DASHBOARD_PAGE.into()));
    connect_library(&window, &library);
    connect_player(&window, &library, &player);

    window.run()?;
    // Ferma anche Soloist se stava ancora aspettando l'abbinamento. Il login di
    // librespot nel browser non si può interrompere: da qui il tempo massimo.
    runtime.shutdown_timeout(SHUTDOWN_TIMEOUT);
    Ok(())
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

fn connect_player(window: &MainWindow, library: &Rc<Library>, player: &SharedPlayer) {
    let play = {
        let (window, player) = (window.as_weak(), player.clone());
        move |track: &TrackUri| {
            if let (Some(window), Some(player)) = (window.upgrade(), player.get()) {
                window.set_loading(true);
                show_result(&window, player.play(track));
            }
        }
    };
    window.on_play({
        let play = play.clone();
        move |item| {
            if let Ok(track) = item.uri.parse() {
                play(&track);
            }
        }
    });
    // Invio nella ricerca: suona il link incollato, altrimenti il primo risultato.
    window.on_search_accepted({
        let library = library.clone();
        move |text| {
            let first = || library.first_result()?.uri.parse().ok();
            if let Some(track) = text.parse().ok().or_else(first) {
                play(&track);
            }
        }
    });

    window.on_toggle_play({
        let (window, player) = (window.as_weak(), player.clone());
        move || {
            let (Some(window), Some(player)) = (window.upgrade(), player.get()) else {
                return;
            };
            // Il pulsante cambia quando arriva l'evento, non qui: mostra lo stato reale.
            let result = if window.get_playing() {
                player.pause()
            } else {
                player.resume()
            };
            show_result(&window, result);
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
                window.set_track(track.as_str().into());
                window.set_duration(clock(duration).into());
                set_position(&window, Duration::ZERO, duration);
                set_playback(&window, true);
                library.show_playing(&track);
            }
            PlayerEvent::Resumed { position } => {
                set_position(&window, position, duration);
                set_playback(&window, true);
            }
            PlayerEvent::Paused { position } => {
                set_position(&window, position, duration);
                set_playback(&window, false);
            }
            PlayerEvent::Position { position } => set_position(&window, position, duration),
            PlayerEvent::TrackEnded { .. } => {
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
