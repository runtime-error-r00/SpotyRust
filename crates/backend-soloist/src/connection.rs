//! Dialogo con il WebSocket di Soloist.

use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use futures_util::{SinkExt, StreamExt};
use player_core::{EndReason, EventSender, PlayerEvent, Repeat, TrackUri};
use tokio::{
    net::TcpStream,
    sync::mpsc,
    time::{MissedTickBehavior, interval},
};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, tungstenite::Message};

use crate::{
    SoloistError,
    protocol::{Command, Event},
    state::State,
};

pub type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

const POSITION_INTERVAL: Duration = Duration::from_secs(1);

/// Comandi dell'app, prima della traduzione per Soloist.
#[derive(Debug)]
pub enum Request {
    Load(TrackUri, Duration),
    Play(TrackUri),
    Pause,
    Resume,
    Seek(Duration),
    Stop,
    Volume(u16),
    Next,
    Previous,
    Shuffle(bool),
    Repeat(Repeat),
    Queue(TrackUri),
    PlayHere,
}

pub async fn open(port: u16) -> Result<Socket, SoloistError> {
    tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{port}"))
        .await
        .map(|(socket, _)| socket)
        .map_err(|e| SoloistError::Connection(e.to_string()))
}

/// Soloist invia lo stato dell'accesso appena ci si connette e a ogni cambiamento.
pub async fn wait_for_login(
    socket: &mut Socket,
    on_pairing: impl FnOnce(),
) -> Result<(), SoloistError> {
    let mut on_pairing = Some(on_pairing);
    while let Some(event) = next_event(socket).await {
        match event {
            Event::AuthState {
                logged_in: true, ..
            } => return Ok(()),
            Event::AuthState {
                logged_in: false, ..
            } => {
                if let Some(on_pairing) = on_pairing.take() {
                    on_pairing();
                }
            }
            _ => {}
        }
    }
    Err(SoloistError::Connection("connessione chiusa".to_owned()))
}

#[derive(Debug, PartialEq, Eq)]
pub enum Ended {
    /// Il `SoloistPlayer` è stato distrutto: l'app si sta chiudendo.
    App,
    /// Soloist si è chiuso o la connessione si è interrotta.
    Soloist,
}

pub async fn run(
    mut socket: Socket,
    requests: &mut mpsc::UnboundedReceiver<Request>,
    events: &EventSender,
) -> Ended {
    let mut session = Session {
        state: State::new(Instant::now()),
        loaded: None,
        seek_on_start: None,
    };
    let mut ticks = interval(POSITION_INTERVAL);
    ticks.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut commands = vec![Command::GetState, Command::GetQueue];
    let mut connected = true;

    while connected {
        for command in commands.drain(..) {
            if let Err(e) = send(&mut socket, &command).await {
                log::error!("comando {command:?} non inviato: {e}");
            }
        }
        let mut out = vec![];
        tokio::select! {
            request = requests.recv() => match request {
                Some(request) => session.request(request, &mut commands, &mut out),
                None => return Ended::App,
            },
            event = next_event(&mut socket) => match event {
                Some(event) => session.event(event, &mut commands, &mut out),
                None => {
                    connected = false;
                    out = session.state.close(EndReason::Failed, Instant::now());
                }
            },
            _ = ticks.tick() => session.state.tick(Instant::now(), &mut out),
        }
        for event in out {
            if events.send(event).is_err() {
                return Ended::App;
            }
        }
    }
    Ended::Soloist
}

struct Session {
    state: State,
    /// Brano preparato con `load`: Soloist sa solo avviarlo subito, quindi glielo
    /// chiediamo alla ripresa.
    loaded: Option<(TrackUri, Duration)>,
    /// Posizione da raggiungere appena parte il brano indicato.
    seek_on_start: Option<(TrackUri, Duration)>,
}

impl Session {
    fn request(
        &mut self,
        request: Request,
        commands: &mut Vec<Command>,
        out: &mut Vec<PlayerEvent>,
    ) {
        let now = Instant::now();
        match request {
            Request::Load(track, position) => {
                self.silence(commands);
                out.extend(self.state.close(EndReason::Skipped, now));
                out.push(PlayerEvent::Paused { position });
                self.loaded = Some((track, position));
            }
            Request::Play(track) => {
                self.loaded = None;
                self.seek_on_start = None;
                self.activate(commands);
                commands.push(play(&track));
            }
            Request::Pause => commands.push(Command::Pause),
            Request::Resume => match self.loaded.take() {
                Some((track, position)) => {
                    self.activate(commands);
                    commands.push(play(&track));
                    self.seek_on_start = Some((track, position));
                }
                None => commands.push(Command::Play { uri: None }),
            },
            Request::Seek(position) => match &mut self.loaded {
                Some((_, loaded)) => {
                    *loaded = position;
                    out.push(PlayerEvent::Position { position });
                }
                None => commands.push(seek(position)),
            },
            Request::Stop => {
                self.loaded = None;
                self.seek_on_start = None;
                self.silence(commands);
                out.extend(self.state.close(EndReason::Stopped, now));
            }
            Request::Volume(volume) => commands.push(Command::SetVolume {
                volume: percent(volume),
            }),
            Request::Next => commands.push(Command::SkipNext),
            Request::Previous => commands.push(Command::SkipPrev),
            Request::Shuffle(enabled) => commands.push(Command::SetShuffle { enabled }),
            // Spotify ha due interruttori: va spento prima quello che non serve.
            Request::Repeat(repeat) => commands.extend(match repeat {
                Repeat::Off => [
                    Command::SetRepeatTrack { enabled: false },
                    Command::SetRepeatContext { enabled: false },
                ],
                Repeat::Context => [
                    Command::SetRepeatTrack { enabled: false },
                    Command::SetRepeatContext { enabled: true },
                ],
                Repeat::Track => [
                    Command::SetRepeatContext { enabled: false },
                    Command::SetRepeatTrack { enabled: true },
                ],
            }),
            Request::Queue(track) => commands.push(Command::AddToQueue {
                uri: track.as_str().to_owned(),
            }),
            Request::PlayHere => commands.push(Command::Activate),
        }
    }

    /// Un brano scelto nell'app deve suonare qui, anche se è attivo un altro dispositivo.
    fn activate(&self, commands: &mut Vec<Command>) {
        if !self.state.is_active() {
            commands.push(Command::Activate);
        }
    }

    /// Mettere in pausa chi è già fermo produrrebbe un errore inutile.
    fn silence(&self, commands: &mut Vec<Command>) {
        if self.state.is_playing() {
            commands.push(Command::Pause);
        }
    }

    fn event(&mut self, event: Event, commands: &mut Vec<Command>, out: &mut Vec<PlayerEvent>) {
        let status_changed = matches!(event, Event::PlaybackChanged { .. });
        out.extend(self.state.apply(event, Instant::now(), unix_ms()));
        // Per esempio riavviato dal telefono dopo uno stop: chiediamo cosa suona.
        if status_changed && self.state.is_playing_unknown() {
            commands.push(Command::GetState);
        }
        if let Some((track, position)) = &self.seek_on_start
            && self.state.listening_to(track)
        {
            commands.push(seek(*position));
            self.seek_on_start = None;
        }
    }
}

fn play(track: &TrackUri) -> Command {
    Command::Play {
        uri: Some(track.as_str().to_owned()),
    }
}

fn seek(position: Duration) -> Command {
    Command::Seek {
        position_ms: u64::try_from(position.as_millis()).unwrap_or(u64::MAX),
    }
}

/// Da 0-65535 a 0-100, arrotondando.
fn percent(volume: u16) -> u8 {
    let max = u32::from(u16::MAX);
    ((u32::from(volume) * 100 + max / 2) / max) as u8
}

/// Da 0-100 a 0-65535: il contrario di [`percent`].
pub fn from_percent(volume: f64) -> u16 {
    (volume.clamp(0.0, 100.0) / 100.0 * f64::from(u16::MAX)).round() as u16
}

fn unix_ms() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64() * 1000.0)
}

async fn send(
    socket: &mut Socket,
    command: &Command,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    socket.send(Message::text(command.to_json()?)).await?;
    Ok(())
}

/// `None` quando la connessione è chiusa. I messaggi non validi vengono ignorati.
async fn next_event(socket: &mut Socket) -> Option<Event> {
    loop {
        match socket.next().await? {
            Ok(Message::Text(text)) => match serde_json::from_str(&text) {
                Ok(event) => return Some(event),
                Err(e) => log::warn!("messaggio di Soloist non valido: {e}"),
            },
            Ok(_) => {}
            Err(e) => {
                log::error!("connessione a Soloist interrotta: {e}");
                return None;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use player_core::event_channel;
    use serde_json::{Value, json};
    use tokio::net::TcpListener;

    use super::*;

    const URI: &str = "spotify:track:4uLU6hMCjMI75M1A2tKUQC";

    #[test]
    fn volume_covers_the_whole_range() {
        assert_eq!([0, u16::MAX / 2, u16::MAX].map(percent), [0, 50, 100]);
        for volume in [0, 40, 100] {
            assert_eq!(percent(from_percent(f64::from(volume))), volume);
        }
    }

    /// Un finto Soloist: abbinamento, poi ripresa di un brano caricato a 60 secondi.
    #[tokio::test]
    async fn pairs_then_starts_a_loaded_track_at_its_position() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
            for logged_in in [false, true] {
                let auth = json!({"type": "auth_state", "logged_in": logged_in,
                    "is_active": false, "device_name": "x"});
                ws.send(Message::text(auth.to_string())).await.unwrap();
            }
            let mut received = vec![];
            while received.len() < 5 {
                let message = ws.next().await.unwrap().unwrap();
                let command: Value = serde_json::from_str(message.to_text().unwrap()).unwrap();
                if command["command"] == "play" {
                    let item = json!({"uri": URI, "entity_type": "track",
                        "decorations": {"playback": {"duration_ms": 200000}}});
                    for event in [
                        json!({"type": "track_changed", "item": item}),
                        json!({"type": "playback_changed", "status": "playing"}),
                    ] {
                        ws.send(Message::text(event.to_string())).await.unwrap();
                    }
                }
                received.push(command);
            }
            received
        });

        let mut socket = open(port).await.unwrap();
        let mut asked_pairing = false;
        wait_for_login(&mut socket, || asked_pairing = true)
            .await
            .unwrap();
        assert!(asked_pairing);

        let (event_tx, mut events) = event_channel();
        let (requests, mut request_rx) = mpsc::unbounded_channel();
        tokio::spawn(async move { run(socket, &mut request_rx, &event_tx).await });
        let position = Duration::from_secs(60);
        requests
            .send(Request::Load(URI.parse().unwrap(), position))
            .unwrap();
        requests.send(Request::Resume).unwrap();

        assert_eq!(
            server.await.unwrap(),
            [
                json!({"type": "command", "command": "get_state"}),
                json!({"type": "command", "command": "get_queue"}),
                json!({"type": "command", "command": "activate"}),
                json!({"type": "command", "command": "play", "uri": URI}),
                json!({"type": "command", "command": "seek", "position_ms": 60000}),
            ]
        );
        assert_eq!(events.recv().await, Some(PlayerEvent::Paused { position }));
        assert!(matches!(
            events.recv().await,
            Some(PlayerEvent::TrackStarted { .. })
        ));
    }

    /// Solo la chiusura di Soloist deve portare a riavviarlo.
    #[tokio::test]
    async fn tells_who_ended_the_connection() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            for close in [true, false] {
                let (stream, _) = listener.accept().await.unwrap();
                let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
                if close {
                    ws.close(None).await.unwrap();
                } else {
                    while ws.next().await.is_some() {}
                }
            }
        });
        let (events, _received) = event_channel();

        let (_requests, mut request_rx) = mpsc::unbounded_channel();
        let socket = open(port).await.unwrap();
        assert_eq!(run(socket, &mut request_rx, &events).await, Ended::Soloist);

        let (requests, mut request_rx) = mpsc::unbounded_channel::<Request>();
        drop(requests);
        let socket = open(port).await.unwrap();
        assert_eq!(run(socket, &mut request_rx, &events).await, Ended::App);
        drop(server);
    }
}
