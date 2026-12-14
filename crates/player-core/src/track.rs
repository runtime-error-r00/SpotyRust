use std::{fmt, str::FromStr};

const PREFIX: &str = "spotify:track:";
const LINK_PREFIX: &str = "https://open.spotify.com/";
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

/// Accetta sia l'URI sia il link di condivisione
/// (`https://open.spotify.com/[intl-xx/]track/<id>?si=...`).
impl FromStr for TrackUri {
    type Err = InvalidTrackUri;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let s = s.trim();
        s.strip_prefix(PREFIX)
            .or_else(|| id_from_link(s))
            .filter(|id| id.len() == ID_LEN && id.bytes().all(|b| b.is_ascii_alphanumeric()))
            .map(|id| Self(format!("{PREFIX}{id}")))
            .ok_or_else(|| InvalidTrackUri(s.to_owned()))
    }
}

fn id_from_link(s: &str) -> Option<&str> {
    let path = s.strip_prefix(LINK_PREFIX)?.split(['?', '#']).next()?;
    let mut parts = path.split('/').skip_while(|part| part.starts_with("intl-"));
    match (parts.next(), parts.next(), parts.next()) {
        (Some("track"), id, None) => id,
        _ => None,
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
    fn accepts_share_link() {
        for s in [
            "https://open.spotify.com/track/4uLU6hMCjMI75M1A2tKUQC",
            " https://open.spotify.com/intl-it/track/4uLU6hMCjMI75M1A2tKUQC?si=abc123 ",
        ] {
            let uri: TrackUri = s.parse().unwrap();
            assert_eq!(uri.as_str(), "spotify:track:4uLU6hMCjMI75M1A2tKUQC");
        }
    }

    #[test]
    fn rejects_everything_else() {
        for s in [
            "",
            "4uLU6hMCjMI75M1A2tKUQC",
            "spotify:album:4uLU6hMCjMI75M1A2tKUQC",
            "https://open.spotify.com/album/4uLU6hMCjMI75M1A2tKUQC",
            "https://open.spotify.com/track/4uLU6hMCjMI75M1A2tKUQC/altro",
            "https://example.com/track/4uLU6hMCjMI75M1A2tKUQC",
            "spotify:track:corto",
            "spotify:track:4uLU6hMCjMI75M1A2tKUQ-",
            "spotify:track:4uLU6hMCjMI75M1A2tKUè",
        ] {
            assert!(s.parse::<TrackUri>().is_err(), "accettato: {s:?}");
        }
    }
}
