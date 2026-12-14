// Su Windows, in release, evita la finestra della console dietro l'app.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod backend;

/// Codice generato da Slint: i nostri lint non si applicano.
mod ui {
    #![allow(clippy::unwrap_used)]
    slint::include_modules!();
}

use std::{
    path::PathBuf,
    sync::{Arc, OnceLock},
    time::Duration,
};

use anyhow::Context;
use player_core::{EventReceiver, EventSender, Player, PlayerError, PlayerEvent, TrackUri};
use slint::{ComponentHandle, Weak};
use ui::{MainWindow, Screen};

/// Vuoto finché l'accesso non riesce. Condiviso tra il thread della UI, che manda
/// i comandi, e il task che completa l'accesso.
type SharedPlayer = Arc<OnceLock<Arc<dyn Player>>>;

fn main() -> anyhow::Result<()> {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("off")).init();

    let dirs = directories::ProjectDirs::from("", "", "spotyrust")
        .context("cartella utente non trovata")?;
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
        dir: dirs.config_local_dir().to_owned(),
        events: event_tx,
        player: player.clone(),
        window: window.as_weak(),
    };
    runtime.spawn(connector.clone().connect(false));

    let handle = runtime.handle().clone();
    window.on_login(move || {
        handle.spawn(connector.clone().connect(true));
    });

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
        let window = window.as_weak();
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

    window.run()?;
    // Non aspetta il login nel browser, che potrebbe essere ancora in corso.
    runtime.shutdown_background();
    Ok(())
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

#[derive(Clone)]
struct Connector {
    dir: PathBuf,
    events: EventSender,
    player: SharedPlayer,
    window: Weak<MainWindow>,
}

impl Connector {
    /// Prova prima l'accesso salvato; con `browser` passa al browser se non basta.
    async fn connect(self, browser: bool) {
        self.show(Screen::Connecting, false, String::new());
        let result = match backend::resume(&self.dir, self.events.clone()).await {
            Ok(None) if browser => {
                self.show(Screen::Connecting, true, String::new());
                backend::login(&self.dir, self.events.clone())
                    .await
                    .map(Some)
            }
            result => result,
        };
        match result {
            Ok(Some(player)) => {
                // Già pieno solo se due accessi si sovrappongono: vale il primo.
                let _ = self.player.set(player);
                self.show(Screen::Player, false, String::new());
            }
            Ok(None) => self.show(Screen::Login, false, String::new()),
            Err(e) => self.show(Screen::Login, false, e.to_string()),
        }
    }

    fn show(&self, screen: Screen, waiting_browser: bool, error: String) {
        // Fallisce solo se la finestra è già chiusa.
        let _ = self.window.upgrade_in_event_loop(move |window| {
            window.set_screen(screen);
            window.set_waiting_browser(waiting_browser);
            window.set_error(error.into());
        });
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
            set_playback(window, true, true);
        }
        PlayerEvent::Resumed { position } => {
            window.set_position(clock(position).into());
            set_playback(window, true, true);
        }
        PlayerEvent::Paused { position } => {
            window.set_position(clock(position).into());
            set_playback(window, true, false);
        }
        PlayerEvent::Position { position } => window.set_position(clock(position).into()),
        PlayerEvent::TrackEnded { .. } => {
            window.set_loaded(false);
            window.set_playing(false);
        }
        PlayerEvent::Error { message, .. } => {
            set_playback(window, false, false);
            window.set_error(message.into());
        }
    }
}

fn set_playback(window: &MainWindow, loaded: bool, playing: bool) {
    window.set_loading(false);
    window.set_loaded(loaded);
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
