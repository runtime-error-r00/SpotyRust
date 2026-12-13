use std::{fmt, str::FromStr};

const PREFIX: &str = "spotify:track:";
const ID_LEN: usize = 22;

/// URI di un brano (`spotify:track:<id>`), valido per costruzione.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TrackUri(String);

impl TrackUri {
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Solo l'ID in base62, senza prefisso.
    pub fn id(&self) -> &str {
        &self.0[PREFIX.len()..]
    }
}

impl FromStr for TrackUri {
    type Err = InvalidTrackUri;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.strip_prefix(PREFIX) {
            Some(id) if id.len() == ID_LEN && id.bytes().all(|b| b.is_ascii_alphanumeric()) => {
                Ok(Self(s.to_owned()))
            }
            _ => Err(InvalidTrackUri(s.to_owned())),
        }
    }
}

impl fmt::Display for TrackUri {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
#[error("URI del brano non valido: {0:?}")]
pub struct InvalidTrackUri(String);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_track_uri() {
        let uri: TrackUri = "spotify:track:4uLU6hMCjMI75M1A2tKUQC".parse().unwrap();
        assert_eq!(uri.id(), "4uLU6hMCjMI75M1A2tKUQC");
        assert_eq!(uri.to_string(), "spotify:track:4uLU6hMCjMI75M1A2tKUQC");
    }

    #[test]
    fn rejects_everything_else() {
        for s in [
            "",
            "4uLU6hMCjMI75M1A2tKUQC",
            "spotify:album:4uLU6hMCjMI75M1A2tKUQC",
            "spotify:track:corto",
            "spotify:track:4uLU6hMCjMI75M1A2tKUQ-",
            "spotify:track:4uLU6hMCjMI75M1A2tKUè",
        ] {
            assert!(s.parse::<TrackUri>().is_err(), "accettato: {s:?}");
        }
    }
}
