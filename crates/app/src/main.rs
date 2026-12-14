// Su Windows, in release, evita la finestra della console dietro l'app.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod backend;
mod config;
mod connector;

/// Codice generato da Slint: i nostri lint non si applicano.
mod ui {
    #![allow(clippy::unwrap_used)]
    slint::include_modules!();
}

use std::{ffi::OsString, time::Duration};

use player_core::{EventReceiver, PlayerError, PlayerEvent, TrackUri};
use slint::{ComponentHandle, Weak};

use config::Paths;
use connector::{Connector, SharedPlayer};
use ui::MainWindow;

const DOWNLOAD_PAGE: &str =
    "https://developer.spotify.com/documentation/soloist/reference/downloads-and-updates";
const API_KEY_PAGE: &str = "https://developer.spotify.com/dashboard/soloist";

/// Quanto aspettare, alla chiusura, che i task in corso si fermino.
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(1);

fn main() -> anyhow::Result<()> {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("off")).init();

    let paths = Paths::create()?;
    // La UI occupa il thread principale: rete e audio girano su questi thread.
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()?;

    let window = MainWindow::new()?;
    let player = SharedPlayer::default();
    let (event_tx, event_rx) = player_core::event_channel();
    runtime.spawn(show_events(event_rx, window.as_weak()));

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
    connect_player(&window, &player);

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

fn connect_player(window: &MainWindow, player: &SharedPlayer) {
    window.on_play_track({
        let (window, player) = (window.as_weak(), player.clone());
        move |text| {
            let (Some(window), Some(player)) = (window.upgrade(), player.get()) else {
                return;
            };
            match text.parse::<TrackUri>() {
                Ok(track) => {
                    window.set_loading(true);
                    show_result(&window, player.play(&track));
                }
                Err(e) => window.set_error(e.to_string().into()),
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

/// Porta gli eventi dal canale async al thread della UI.
async fn show_events(mut events: EventReceiver, window: Weak<MainWindow>) {
    while let Some(event) = events.recv().await {
        if window
            .upgrade_in_event_loop(move |window| show_event(&window, event))
            .is_err()
        {
            return;
        }
    }
}

fn show_event(window: &MainWindow, event: PlayerEvent) {
    match event {
        PlayerEvent::TrackStarted {
            track, duration, ..
        } => {
            window.set_track(track.as_str().into());
            window.set_duration(clock(duration).into());
            window.set_position(clock(Duration::ZERO).into());
            set_playback(window, true);
        }
        PlayerEvent::Resumed { position } => {
            window.set_position(clock(position).into());
            set_playback(window, true);
        }
        PlayerEvent::Paused { position } => {
            window.set_position(clock(position).into());
            set_playback(window, false);
        }
        PlayerEvent::Position { position } => window.set_position(clock(position).into()),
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
