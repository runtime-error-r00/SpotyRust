//! Cartelle e impostazioni dell'utente, sempre fuori dal repository.

use std::{
    fs, io,
    path::{Path, PathBuf},
};

use anyhow::Context;
use serde::{Deserialize, Serialize};

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Vero dopo la configurazione iniziale. La chiave vera la conserva Soloist.
    pub soloist_key_saved: bool,
    /// Identifica l'app registrata dall'utente per la Web API. Non è un segreto.
    pub client_id: String,
    pub shortcuts: Shortcuts,
    /// Playlist, album e artisti come elenco invece che a griglia.
    pub list_view: bool,
    /// Quota di Titolo e Artista nello spazio delle colonne; Album prende il resto.
    pub columns: Option<[f32; 2]>,
}

/// Le quote come le scrive l'interfaccia, `None` se il file ne ha di assurde.
pub fn columns(saved: Option<[f32; 2]>) -> Option<[f32; 2]> {
    saved.filter(|&[title, artist]| {
        title >= MIN_COLUMN && artist >= MIN_COLUMN && title + artist <= 1.0 - MIN_COLUMN
    })
}

/// Uguale al minimo che l'interfaccia lascia trascinando.
const MIN_COLUMN: f32 = 0.1;

/// Tasti scritti come "Ctrl+K", "Shift+Alt+Right" o "Space".
#[derive(Clone, Serialize, Deserialize, PartialEq, Debug)]
#[serde(default)]
pub struct Shortcuts {
    pub search: String,
    pub play_pause: String,
    pub next: String,
    pub previous: String,
    pub queue_panel: String,
    pub add_to_queue: String,
    pub mini_player: String,
    pub shortcuts: String,
}

impl Default for Shortcuts {
    fn default() -> Self {
        Self {
            search: "Ctrl+K".into(),
            play_pause: "Space".into(),
            next: "Ctrl+Right".into(),
            previous: "Ctrl+Left".into(),
            queue_panel: "Q".into(),
            add_to_queue: "A".into(),
            mini_player: "M".into(),
            shortcuts: "?".into(),
        }
    }
}

#[derive(Clone)]
pub struct Paths {
    pub config_dir: PathBuf,
    /// Dove l'utente estrae l'archivio di Soloist.
    pub soloist_dir: PathBuf,
    pub soloist_data: PathBuf,
    pub soloist_cache: PathBuf,
    pub covers: PathBuf,
}

impl Paths {
    /// Crea le cartelle che l'utente deve trovare già pronte.
    pub fn create() -> anyhow::Result<Self> {
        let dirs = directories::ProjectDirs::from("", "", "oxide")
            .context("cartella utente non trovata")?;
        let data = dirs.data_local_dir();
        let paths = Self {
            config_dir: dirs.config_local_dir().to_owned(),
            soloist_dir: data.join("soloist"),
            soloist_data: data.join("soloist-session"),
            soloist_cache: dirs.cache_dir().join("soloist"),
            covers: dirs.cache_dir().join("covers"),
        };
        for dir in [&paths.config_dir, &paths.soloist_data] {
            fs::create_dir_all(dir)?;
            make_private(dir)?;
        }
        fs::create_dir_all(&paths.soloist_dir)?;
        Ok(paths)
    }

    /// Cerca Soloist nella sua cartella e nelle sottocartelle dirette, perché
    /// alcuni programmi estraggono l'archivio in una cartella nuova.
    pub fn find_soloist(&self) -> Option<PathBuf> {
        let name = format!("soloist{}", std::env::consts::EXE_SUFFIX);
        let subdirs = fs::read_dir(&self.soloist_dir).ok()?.flatten();
        std::iter::once(self.soloist_dir.clone())
            .chain(subdirs.map(|entry| entry.path()))
            .map(|dir| dir.join(&name))
            .find(|exe| exe.is_file())
    }

    pub fn config_file(&self) -> PathBuf {
        self.config_dir.join("config.json")
    }
}

impl Config {
    pub fn load(paths: &Paths) -> anyhow::Result<Self> {
        let file = paths.config_file();
        match fs::read_to_string(&file) {
            Ok(text) => serde_json::from_str(&text)
                .with_context(|| format!("configurazione non valida in {}", file.display())),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e).with_context(|| format!("{} non leggibile", file.display())),
        }
    }

    pub fn save(&self, paths: &Paths) -> anyhow::Result<()> {
        let file = paths.config_file();
        fs::write(&file, serde_json::to_string_pretty(self)?)
            .with_context(|| format!("{} non scrivibile", file.display()))
    }
}

/// Contiene credenziali: su Linux la cartella è accessibile solo all'utente.
/// Su Windows AppData lo è già.
#[cfg(unix)]
fn make_private(dir: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(dir, fs::Permissions::from_mode(0o700))
}

#[cfg(not(unix))]
fn make_private(_dir: &Path) -> io::Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn rejects_columns_that_do_not_fit() {
        assert_eq!(columns(Some([0.4, 0.3])), Some([0.4, 0.3]));
        assert_eq!(columns(Some([0.05, 0.3])), None);
        assert_eq!(columns(Some([0.6, 0.35])), None);
        assert_eq!(columns(None), None);
    }

    use super::*;

    fn paths(name: &str) -> Paths {
        let root = std::env::temp_dir().join(format!("oxide-{name}-{}", std::process::id()));
        let paths = Paths {
            config_dir: root.clone(),
            soloist_dir: root.join("soloist"),
            soloist_data: root.join("data"),
            soloist_cache: root.join("cache"),
            covers: root.join("covers"),
        };
        fs::create_dir_all(&paths.soloist_dir).unwrap();
        paths
    }

    #[test]
    fn config_survives_a_restart() {
        let paths = paths("config");
        assert!(!Config::load(&paths).unwrap().soloist_key_saved);
        Config {
            soloist_key_saved: true,
            client_id: "id".to_owned(),
            ..Config::default()
        }
        .save(&paths)
        .unwrap();
        let config = Config::load(&paths).unwrap();
        assert!(config.soloist_key_saved);
        assert_eq!(config.client_id, "id");
        fs::remove_dir_all(&paths.config_dir).unwrap();
    }

    #[test]
    fn finds_soloist_also_in_a_subfolder() {
        let paths = paths("find");
        assert_eq!(paths.find_soloist(), None);
        let exe = paths
            .soloist_dir
            .join("soloist_release")
            .join(format!("soloist{}", std::env::consts::EXE_SUFFIX));
        fs::create_dir_all(exe.parent().unwrap()).unwrap();
        fs::write(&exe, "").unwrap();
        assert_eq!(paths.find_soloist(), Some(exe));
        fs::remove_dir_all(&paths.config_dir).unwrap();
    }
}
