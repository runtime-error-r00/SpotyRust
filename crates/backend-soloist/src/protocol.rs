//! Messaggi JSON del WebSocket di Soloist: solo i campi che usiamo.
//! <https://developer.spotify.com/documentation/soloist/reference/websocket-api>

use serde::{Deserialize, Serialize};

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Event {
    AuthState {
        logged_in: bool,
        is_active: bool,
    },
    PlaybackState {
        status: Status,
        item: Option<Entity>,
        context: Option<Entity>,
        position: Option<Position>,
        volume: Option<f64>,
        options: Option<Options>,
        is_active: bool,
    },
    VolumeChanged {
        volume: f64,
    },
    OptionsChanged {
        options: Options,
    },
    ContextChanged {
        context: Option<Entity>,
    },
    QueueChanged {
        #[serde(default)]
        upcoming: Vec<QueueEntry>,
    },
    TrackChanged {
        item: Option<Entity>,
    },
    PlaybackChanged {
        status: Status,
    },
    PositionSync {
        position: Position,
    },
    DeviceChanged {
        is_active: bool,
    },
    Error {
        message: String,
    },
    #[serde(other)]
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Idle,
    Playing,
    Paused,
    Buffering,
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct Entity {
    pub uri: String,
    pub decorations: Decorations,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct Decorations {
    pub identity: Identity,
    pub visual_identity: VisualIdentity,
    pub creators: Vec<Creator>,
    pub playback: Playback,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct Identity {
    pub name: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct VisualIdentity {
    pub cover: Vec<Cover>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct Cover {
    pub url: String,
    pub size: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct Creator {
    pub entity: Entity,
}

#[derive(Debug, Deserialize)]
pub struct QueueEntry {
    #[serde(default)]
    pub source: String,
    pub item: Entity,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct Options {
    pub shuffle: bool,
    /// "off", "context" o "track".
    pub repeat: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct Playback {
    pub duration_ms: f64,
}

/// La documentazione parla di "number": con `f64` accettiamo anche i decimali.
#[derive(Debug, Deserialize)]
pub struct Position {
    pub position_ms: f64,
    /// Ora Unix in cui la posizione era esatta.
    pub timestamp_ms: f64,
    pub speed: f64,
}

#[derive(Debug, PartialEq, Serialize)]
#[serde(tag = "command", rename_all = "snake_case")]
pub enum Command {
    GetState,
    /// Sposta la riproduzione su Soloist.
    Activate,
    Play {
        #[serde(skip_serializing_if = "Option::is_none")]
        uri: Option<String>,
    },
    Pause,
    Seek {
        position_ms: u64,
    },
    SetVolume {
        volume: u8,
    },
    SkipNext,
    SkipPrev,
    SetShuffle {
        enabled: bool,
    },
    SetRepeatContext {
        enabled: bool,
    },
    SetRepeatTrack {
        enabled: bool,
    },
    /// Solo brani.
    AddToQueue {
        uri: String,
    },
    GetQueue,
}

impl Command {
    pub fn to_json(&self) -> serde_json::Result<String> {
        #[derive(Serialize)]
        struct Message<'a> {
            r#type: &'static str,
            #[serde(flatten)]
            command: &'a Command,
        }
        serde_json::to_string(&Message {
            r#type: "command",
            command: self,
        })
    }
}
