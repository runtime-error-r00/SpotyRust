//! Porta l'app dalla configurazione a un [`Player`] pronto.

use std::sync::{Arc, OnceLock};

use anyhow::Context;
use player_core::{EventSender, Player};
use slint::Weak;

use crate::{
    backend,
    config::{Backend, Config, Paths},
    ui::{MainWindow, Screen},
};

const SOLOIST_NOT_FOUND: &str = "Soloist non trovato: estrai l'archivio nella cartella indicata";

/// Da quanti giorni prima della scadenza avvisare.
const EXPIRY_WARNING_DAYS: u32 = 14;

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
        let mut config = match Config::load(&self.paths) {
            Ok(config) => config,
            Err(e) => return self.setup(format!("{e:#}")),
        };
        if let Some(key) = config.soloist_api_key.take()
            && let Err(e) = self.save_key(&mut config, &key).await
        {
            return self.setup(format!("{e:#}"));
        }
        self.connect(config, false).await;
    }

    /// `key` vuota significa tenere quella già salvata.
    pub async fn use_soloist(self, key: String) {
        // Un file illeggibile non deve impedire di rifare la configurazione.
        let mut config = Config::load(&self.paths).unwrap_or_default();
        config.backend = Some(Backend::Soloist);
        let key = key.trim();
        let saved = if key.is_empty() {
            config.save(&self.paths)
        } else {
            self.save_key(&mut config, key).await
        };
        match saved {
            Ok(()) => self.connect(config, true).await,
            Err(e) => self.setup(format!("{e:#}")),
        }
    }

    pub async fn use_librespot(self) {
        let mut config = Config::load(&self.paths).unwrap_or_default();
        config.backend = Some(Backend::Librespot);
        match config.save(&self.paths) {
            Ok(()) => self.connect(config, true).await,
            Err(e) => self.setup(format!("{e:#}")),
        }
    }

    async fn save_key(&self, config: &mut Config, key: &str) -> anyhow::Result<()> {
        let exe = self.paths.find_soloist().context(SOLOIST_NOT_FOUND)?;
        backend::save_soloist_key(&self.paths, &exe, key).await?;
        config.soloist_key_saved = true;
        config.save(&self.paths)
    }

    async fn connect(self, config: Config, interactive: bool) {
        let has_key = config.soloist_key_saved;
        let _ = self
            .window
            .upgrade_in_event_loop(move |window| window.set_has_key(has_key));
        match config.backend {
            Some(Backend::Soloist) if has_key => self.connect_soloist().await,
            Some(Backend::Librespot) => self.connect_librespot(interactive).await,
            _ => self.setup(String::new()),
        }
    }

    async fn connect_soloist(self) {
        let Some(exe) = self.paths.find_soloist() else {
            return self.setup(SOLOIST_NOT_FOUND.to_owned());
        };
        self.show(Screen::Connecting, "Avvio di Soloist...", String::new());
        let pairing = format!(
            "Apri Spotify sul telefono o sul PC, nella stessa rete, premi l'icona dei \
             dispositivi e scegli \"{}\". Serve solo la prima volta.",
            backend::DEVICE_NAME
        );
        let on_pairing = || self.show(Screen::Connecting, &pairing, String::new());
        let events = self.events.clone();
        match backend::soloist(&self.paths, exe, events, on_pairing).await {
            Ok((player, expires_in_days)) => {
                let warning = expires_in_days
                    .filter(|days| *days <= EXPIRY_WARNING_DAYS)
                    .map(|days| {
                        format!(
                            "Soloist scade tra {days} giorni: scarica la nuova versione, \
                             chiudi l'app e sostituiscila."
                        )
                    });
                self.ready(player, &warning.unwrap_or_default());
            }
            Err(e) => self.setup(e.to_string()),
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
            Ok(Some(player)) => self.ready(player, ""),
            Ok(None) => self.setup("Accesso scaduto".to_owned()),
            Err(e) => self.setup(e.to_string()),
        }
    }

    fn ready(&self, player: Arc<dyn Player>, notice: &str) {
        // Già pieno solo se due accessi si sovrappongono: vale il primo.
        let _ = self.player.set(player);
        self.show(Screen::Player, notice, String::new());
    }

    fn setup(&self, error: String) {
        self.show(Screen::Setup, "", error);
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
