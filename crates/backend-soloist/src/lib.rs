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

use player_core::{EventSender, Player, PlayerError, PlayerEvent, Repeat, TrackUri};
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncWriteExt, BufReader},
    process::{Child, Command},
    sync::{mpsc, watch},
};

use connection::{Ended, Request};

/// Nome con cui Soloist compare tra i dispositivi nell'app Spotify.
pub const DEVICE_NAME: &str = "Oxide";

const STARTUP_TIMEOUT: Duration = Duration::from_secs(20);
/// Attesa prima di riavviare Soloist chiuso da solo, e tentativi prima di arrendersi.
const RESTART_DELAY: Duration = Duration::from_secs(2);
const RESTARTS: u32 = 3;
const EXIT_EXPIRED: i32 = 10;

pub struct Config {
    pub exe: PathBuf,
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
    #[error("API key non salvata: {0}")]
    ApiKey(String),
    #[error("Soloist non risponde")]
    Timeout,
    #[error("impossibile avviare Soloist: {0}")]
    Start(#[from] std::io::Error),
    #[error("connessione a Soloist non riuscita: {0}")]
    Connection(String),
}

/// Quando viene distrutto si ferma anche il processo di Soloist.
pub struct SoloistPlayer {
    requests: mpsc::UnboundedSender<Request>,
    expires_in_days: Option<u32>,
}

/// Un Soloist avviato e già collegato all'account.
struct Running {
    process: Child,
    socket: connection::Socket,
    logs: watch::Receiver<Logs>,
}

impl SoloistPlayer {
    /// Avvia Soloist e attende che sia collegato a un account. Se serve
    /// l'abbinamento chiama `on_pairing` e aspetta che l'utente lo completi.
    pub async fn start(
        config: Config,
        events: EventSender,
        on_pairing: impl FnOnce(),
    ) -> Result<Self, SoloistError> {
        let running = launch(&config, on_pairing).await?;
        let expires_in_days = running.logs.borrow().expires_in_days;
        let (requests, request_rx) = mpsc::unbounded_channel();
        tokio::spawn(supervise(config, running, request_rx, events));
        Ok(Self {
            requests,
            expires_in_days,
        })
    }

    /// Giorni di validità rimasti a questa versione di Soloist, se li ha comunicati.
    pub fn expires_in_days(&self) -> Option<u32> {
        self.expires_in_days
    }

    fn send(&self, request: Request) -> Result<(), PlayerError> {
        self.requests
            .send(request)
            .map_err(|_| PlayerError::NotRunning)
    }
}

async fn launch(config: &Config, on_pairing: impl FnOnce()) -> Result<Running, SoloistError> {
    tokio::fs::create_dir_all(&config.data_dir).await?;
    tokio::fs::create_dir_all(&config.cache_dir).await?;
    let port_file = config.data_dir.join("ws.port");
    // Rimasto da una chiusura forzata, indicherebbe una porta sbagliata.
    match tokio::fs::remove_file(&port_file).await {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
        _ => {}
    }

    let mut process = spawn(config)?;
    let logs = read_logs(process.stdout.take(), process.stderr.take());

    let port = tokio::select! {
        port = wait_for_port(&port_file) => port,
        status = process.wait() => return Err(exit_error(status?, &logs.borrow().last_line)),
        () = tokio::time::sleep(STARTUP_TIMEOUT) => return Err(SoloistError::Timeout),
    };
    let mut socket = connection::open(port).await?;
    tokio::select! {
        result = connection::wait_for_login(&mut socket, on_pairing) => result?,
        status = process.wait() => return Err(exit_error(status?, &logs.borrow().last_line)),
    }

    Ok(Running {
        process,
        socket,
        logs,
    })
}

/// Riavvia Soloist se si chiude da solo. Finisce quando l'app non lo usa più.
async fn supervise(
    config: Config,
    mut running: Running,
    mut requests: mpsc::UnboundedReceiver<Request>,
    events: EventSender,
) {
    loop {
        let Running {
            process, socket, ..
        } = running;
        if connection::run(socket, &mut requests, &events).await == Ended::App {
            return;
        }
        drop(process);
        let mut failures = 0;
        running = loop {
            tokio::time::sleep(RESTART_DELAY).await;
            // I comandi dati mentre era fermo non valgono più.
            while requests.try_recv().is_ok() {}
            // Se chiedesse l'abbinamento non c'è modo di farlo qui: scade il tempo.
            match tokio::time::timeout(STARTUP_TIMEOUT, launch(&config, || {})).await {
                Ok(Ok(running)) => break running,
                Ok(Err(e)) => log::warn!("riavvio di Soloist non riuscito: {e}"),
                Err(_) => log::warn!("riavvio di Soloist non riuscito: nessun accesso"),
            }
            failures += 1;
            if failures == RESTARTS {
                let _ = events.send(PlayerEvent::Error {
                    track: None,
                    message: "Soloist si è chiuso e non riparte: riavvia l'app".to_owned(),
                });
                return;
            }
        };
        log::info!("Soloist riavviato");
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

    fn next(&self) -> Result<(), PlayerError> {
        self.send(Request::Next)
    }

    fn previous(&self) -> Result<(), PlayerError> {
        self.send(Request::Previous)
    }

    fn set_shuffle(&self, enabled: bool) -> Result<(), PlayerError> {
        self.send(Request::Shuffle(enabled))
    }

    fn set_repeat(&self, repeat: Repeat) -> Result<(), PlayerError> {
        self.send(Request::Repeat(repeat))
    }

    fn add_to_queue(&self, track: &TrackUri) -> Result<(), PlayerError> {
        self.send(Request::Queue(track.clone()))
    }

    fn play_here(&self) -> Result<(), PlayerError> {
        self.send(Request::PlayHere)
    }
}

/// Affida la API key a Soloist, che la conserva nella propria cartella dati. Passa
/// da stdin: in riga di comando la vedrebbero anche gli altri programmi.
pub async fn save_api_key(exe: &Path, data_dir: &Path, key: &str) -> Result<(), SoloistError> {
    let mut command = Command::new(exe);
    command
        .arg("setup-api-key")
        .arg("--data-dir")
        .arg(data_dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    hide_console(&mut command);
    let mut process = command.spawn()?;
    if let Some(mut stdin) = process.stdin.take() {
        stdin.write_all(format!("{key}\n").as_bytes()).await?;
    }
    let output = process.wait_with_output().await?;
    if output.status.success() {
        Ok(())
    } else {
        let reason = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        Err(SoloistError::ApiKey(reason))
    }
}

fn spawn(config: &Config) -> std::io::Result<Child> {
    let mut command = Command::new(&config.exe);
    command
        .args(["--device-name", DEVICE_NAME, "--ws", "127.0.0.1:0"])
        .arg("--data-dir")
        .arg(&config.data_dir)
        .arg("--cache-dir")
        .arg(&config.cache_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    hide_console(&mut command);
    command.spawn()
}

/// Su Windows un programma da riga di comando aprirebbe una finestra.
fn hide_console(_command: &mut Command) {
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        _command.creation_flags(CREATE_NO_WINDOW);
    }
}

/// Quello che ci serve dei log di Soloist.
#[derive(Default)]
struct Logs {
    /// Spiega un'eventuale chiusura.
    last_line: String,
    expires_in_days: Option<u32>,
}

impl Logs {
    fn add(&mut self, line: String) {
        if let Some(days) = expiry(&line) {
            self.expires_in_days = Some(days);
        }
        if !line.trim().is_empty() {
            self.last_line = line;
        }
    }
}

/// Riconosce la riga `<data>: client expires in 89 days`.
fn expiry(line: &str) -> Option<u32> {
    let (_, rest) = line.split_once("client expires in ")?;
    rest.split(' ').next()?.parse().ok()
}

/// Legge di continuo l'output di Soloist, che altrimenti si bloccherebbe a buffer
/// pieno.
fn read_logs(
    stdout: Option<impl AsyncRead + Send + Unpin + 'static>,
    stderr: Option<impl AsyncRead + Send + Unpin + 'static>,
) -> watch::Receiver<Logs> {
    let (tx, rx) = watch::channel(Logs::default());
    tokio::spawn(read_lines(stdout, tx.clone()));
    tokio::spawn(read_lines(stderr, tx));
    rx
}

async fn read_lines(output: Option<impl AsyncRead + Unpin>, logs: watch::Sender<Logs>) {
    let Some(output) = output else { return };
    let mut reader = BufReader::new(output);
    let mut bytes = vec![];
    // A byte e non a righe di testo: un carattere non valido non deve fermare la lettura.
    while matches!(reader.read_until(b'\n', &mut bytes).await, Ok(n) if n > 0) {
        let line = String::from_utf8_lossy(&bytes).trim_end().to_owned();
        log::debug!("{line}");
        logs.send_modify(|logs| logs.add(line));
        bytes.clear();
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_expiry_from_the_logs() {
        let mut logs = Logs::default();
        logs.add("2026-12-14 15:20:38.902: client expires in 89 days".to_owned());
        logs.add("2026-12-14 15:20:38.936: running".to_owned());
        logs.add(String::new());
        assert_eq!(logs.expires_in_days, Some(89));
        assert!(logs.last_line.ends_with("running"));
    }
}
