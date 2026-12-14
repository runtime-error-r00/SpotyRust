//! Porta l'app dalla configurazione a un [`Player`] pronto.

use std::sync::{Arc, OnceLock};

use player_core::{EventSender, Player};
use slint::Weak;

use crate::{
    backend,
    config::{Backend, Config, Paths},
    ui::{MainWindow, Screen},
};

/// Vuoto finché l'accesso non riesce. Condiviso tra il thread della UI, che manda
/// i comandi, e il task che completa l'accesso.
pub type SharedPlayer = Arc<OnceLock<Arc<dyn Player>>>;

#[derive(Clone)]
pub struct Connector {
    pub paths: Paths,
    pub events: EventSender,
    pub player: SharedPlayer,
    pub window: Weak<MainWindow>,
}

impl Connector {
    /// All'avvio: usa la configurazione salvata, senza mai aprire il browser.
    pub async fn start(self) {
        match Config::load(&self.paths) {
            Ok(config) => self.connect(config, false).await,
            Err(e) => self.show(Screen::Setup, "", format!("{e:#}")),
        }
    }

    /// `key` vuota significa tenere quella già salvata.
    pub async fn use_soloist(self, key: String) {
        self.configure(|config| {
            config.backend = Some(Backend::Soloist);
            if !key.trim().is_empty() {
                config.soloist_api_key = key.trim().to_owned();
            }
        })
        .await;
    }

    pub async fn use_librespot(self) {
        self.configure(|config| config.backend = Some(Backend::Librespot))
            .await;
    }

    async fn configure(self, change: impl FnOnce(&mut Config)) {
        // Un file illeggibile non deve impedire di rifare la configurazione.
        let mut config = Config::load(&self.paths).unwrap_or_default();
        change(&mut config);
        match config.save(&self.paths) {
            Ok(()) => self.connect(config, true).await,
            Err(e) => self.show(Screen::Setup, "", format!("{e:#}")),
        }
    }

    async fn connect(self, config: Config, interactive: bool) {
        let has_key = !config.soloist_api_key.is_empty();
        let _ = self
            .window
            .upgrade_in_event_loop(move |window| window.set_has_key(has_key));
        match config.backend {
            None => self.show(Screen::Setup, "", String::new()),
            Some(Backend::Soloist) => self.connect_soloist(config.soloist_api_key).await,
            Some(Backend::Librespot) => self.connect_librespot(interactive).await,
        }
    }

    async fn connect_soloist(self, api_key: String) {
        let Some(exe) = self.paths.find_soloist() else {
            return self.show(
                Screen::Setup,
                "",
                "Soloist non trovato: estrai l'archivio nella cartella indicata".to_owned(),
            );
        };
        if api_key.is_empty() {
            return self.show(Screen::Setup, "", "Manca la API key".to_owned());
        }
        self.show(Screen::Connecting, "Avvio di Soloist...", String::new());
        let pairing = format!(
            "Apri Spotify sul telefono o sul PC, nella stessa rete, premi l'icona dei \
             dispositivi e scegli \"{}\". Serve solo la prima volta.",
            backend::DEVICE_NAME
        );
        let on_pairing = || self.show(Screen::Connecting, &pairing, String::new());
        let events = self.events.clone();
        match backend::soloist(&self.paths, exe, api_key, events, on_pairing).await {
            Ok(player) => self.ready(player),
            Err(e) => self.show(Screen::Setup, "", e.to_string()),
        }
    }

    /// Prova prima l'accesso salvato; se è `interactive` e non basta, apre il browser.
    async fn connect_librespot(self, interactive: bool) {
        self.show(
            Screen::Connecting,
            "Connessione a Spotify...",
            String::new(),
        );
        let result = match backend::librespot_resume(&self.paths, self.events.clone()).await {
            Ok(None) if interactive => {
                self.show(
                    Screen::Connecting,
                    "Completa l'accesso nel browser",
                    String::new(),
                );
                backend::librespot_login(&self.paths, self.events.clone())
                    .await
                    .map(Some)
            }
            result => result,
        };
        match result {
            Ok(Some(player)) => self.ready(player),
            Ok(None) => self.show(Screen::Setup, "", "Accesso scaduto".to_owned()),
            Err(e) => self.show(Screen::Setup, "", e.to_string()),
        }
    }

    fn ready(&self, player: Arc<dyn Player>) {
        // Già pieno solo se due accessi si sovrappongono: vale il primo.
        let _ = self.player.set(player);
        self.show(Screen::Player, "", String::new());
    }

    fn show(&self, screen: Screen, message: &str, error: String) {
        let message = message.to_owned();
        // Fallisce solo se la finestra è già chiusa.
        let _ = self.window.upgrade_in_event_loop(move |window| {
            window.set_screen(screen);
            window.set_message(message.into());
            window.set_error(error.into());
        });
    }
}
