//! Implementazione di [`player_core::Player`] basata su Spotify Soloist, il player
//! headless ufficiale: un processo separato comandato via WebSocket locale.
//!
//! Soloist non si può ridistribuire: ogni utente lo scarica da Spotify e usa la
//! propria API key.

mod connection;
mod protocol;
mod state;

use std::{
    path::{Path, PathBuf},
    process::{ExitStatus, Stdio},
    time::Duration,
};

use player_core::{EventSender, Player, PlayerError, TrackUri};
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, BufReader},
    process::{Child, Command},
    sync::{mpsc, watch},
};

use connection::Request;

/// Nome con cui Soloist compare tra i dispositivi nell'app Spotify.
pub const DEVICE_NAME: &str = "spotyrust";

const STARTUP_TIMEOUT: Duration = Duration::from_secs(20);
const EXIT_EXPIRED: i32 = 10;

pub struct Config {
    pub exe: PathBuf,
    pub api_key: String,
    /// Sessione salvata: cancellarla significa ripetere l'abbinamento.
    pub data_dir: PathBuf,
    pub cache_dir: PathBuf,
}

#[derive(Debug, thiserror::Error)]
pub enum SoloistError {
    #[error("questa versione di Soloist è scaduta: scarica quella nuova")]
    Expired,
    #[error("Soloist si è chiuso: {0}")]
    Exited(String),
    #[error("Soloist non risponde")]
    Timeout,
    #[error("impossibile avviare Soloist: {0}")]
    Start(#[from] std::io::Error),
    #[error("connessione a Soloist non riuscita: {0}")]
    Connection(String),
}

pub struct SoloistPlayer {
    requests: mpsc::UnboundedSender<Request>,
    /// Il processo termina quando questo valore viene distrutto.
    _process: Child,
}

impl SoloistPlayer {
    /// Avvia Soloist e attende che sia collegato a un account. Se serve
    /// l'abbinamento chiama `on_pairing` e aspetta che l'utente lo completi.
    pub async fn start(
        config: Config,
        events: EventSender,
        on_pairing: impl FnOnce(),
    ) -> Result<Self, SoloistError> {
        tokio::fs::create_dir_all(&config.data_dir).await?;
        tokio::fs::create_dir_all(&config.cache_dir).await?;
        let port_file = config.data_dir.join("ws.port");
        // Rimasto da una chiusura forzata, indicherebbe una porta sbagliata.
        match tokio::fs::remove_file(&port_file).await {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
            _ => {}
        }

        let mut process = spawn(&config)?;
        let last_line = last_line(process.stderr.take());

        let port = tokio::select! {
            port = wait_for_port(&port_file) => port,
            status = process.wait() => return Err(exit_error(status?, &last_line.borrow())),
            () = tokio::time::sleep(STARTUP_TIMEOUT) => return Err(SoloistError::Timeout),
        };
        let mut socket = connection::open(port).await?;
        tokio::select! {
            result = connection::wait_for_login(&mut socket, on_pairing) => result?,
            status = process.wait() => return Err(exit_error(status?, &last_line.borrow())),
        }

        let (requests, request_rx) = mpsc::unbounded_channel();
        tokio::spawn(connection::run(socket, request_rx, events));
        Ok(Self {
            requests,
            _process: process,
        })
    }

    fn send(&self, request: Request) -> Result<(), PlayerError> {
        self.requests
            .send(request)
            .map_err(|_| PlayerError::NotRunning)
    }
}

impl Player for SoloistPlayer {
    fn load(&self, track: &TrackUri, position: Duration) -> Result<(), PlayerError> {
        self.send(Request::Load(track.clone(), position))
    }

    fn play(&self, track: &TrackUri) -> Result<(), PlayerError> {
        self.send(Request::Play(track.clone()))
    }

    fn pause(&self) -> Result<(), PlayerError> {
        self.send(Request::Pause)
    }

    fn resume(&self) -> Result<(), PlayerError> {
        self.send(Request::Resume)
    }

    fn seek(&self, position: Duration) -> Result<(), PlayerError> {
        self.send(Request::Seek(position))
    }

    fn stop(&self) -> Result<(), PlayerError> {
        self.send(Request::Stop)
    }

    fn set_volume(&self, volume: u16) -> Result<(), PlayerError> {
        self.send(Request::Volume(volume))
    }
}

fn spawn(config: &Config) -> std::io::Result<Child> {
    let mut command = Command::new(&config.exe);
    command
        .args(["--device-name", DEVICE_NAME, "--ws", "127.0.0.1:0"])
        // Soloist accetta la chiave solo così: gli altri processi dello stesso
        // utente possono leggerla.
        .arg("--api-key")
        .arg(&config.api_key)
        .arg("--data-dir")
        .arg(&config.data_dir)
        .arg("--cache-dir")
        .arg(&config.cache_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command.spawn()
}

/// Legge di continuo l'output di Soloist, che altrimenti si bloccherebbe a buffer
/// pieno, e tiene l'ultima riga per spiegare un'eventuale chiusura.
fn last_line(output: Option<impl AsyncRead + Send + Unpin + 'static>) -> watch::Receiver<String> {
    let (tx, rx) = watch::channel(String::new());
    if let Some(output) = output {
        tokio::spawn(async move {
            let mut lines = BufReader::new(output).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                log::debug!("soloist: {line}");
                if !line.trim().is_empty() {
                    tx.send_replace(line);
                }
            }
        });
    }
    rx
}

async fn wait_for_port(file: &Path) -> u16 {
    loop {
        // Il file può esistere già ma essere ancora vuoto.
        if let Ok(text) = tokio::fs::read_to_string(file).await
            && let Ok(port) = text.trim().parse()
        {
            return port;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

fn exit_error(status: ExitStatus, last_line: &str) -> SoloistError {
    match status.code() {
        Some(EXIT_EXPIRED) => SoloistError::Expired,
        _ if last_line.is_empty() => SoloistError::Exited(status.to_string()),
        _ => SoloistError::Exited(last_line.to_owned()),
    }
}
