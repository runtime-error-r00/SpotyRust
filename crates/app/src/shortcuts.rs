//! Trasforma i tasti scritti nella configurazione in quelli che la UI confronta.

use slint::platform::Key;

use crate::{config, ui};

/// Nomi accettati per i tasti che non sono un carattere, e come li mostra l'app.
const NAMED: [(&str, Key, &str); 16] = [
    ("space", Key::Space, "Spazio"),
    ("right", Key::RightArrow, "→"),
    ("left", Key::LeftArrow, "←"),
    ("up", Key::UpArrow, "↑"),
    ("down", Key::DownArrow, "↓"),
    ("enter", Key::Return, "Invio"),
    ("tab", Key::Tab, "Tab"),
    ("home", Key::Home, "Home"),
    ("end", Key::End, "Fine"),
    ("pageup", Key::PageUp, "Pag Su"),
    ("pagedown", Key::PageDown, "Pag Giù"),
    ("f1", Key::F1, "F1"),
    ("f2", Key::F2, "F2"),
    ("f3", Key::F3, "F3"),
    ("f4", Key::F4, "F4"),
    ("f5", Key::F5, "F5"),
];

/// `None` se il testo non descrive un tasto.
pub fn parse(spec: &str) -> Option<ui::Shortcut> {
    let mut parts: Vec<&str> = spec.split('+').map(str::trim).collect();
    let name = parts.pop().filter(|name| !name.is_empty())?;
    let mut shortcut = ui::Shortcut::default();
    let mut label = Vec::new();
    for modifier in parts {
        match modifier.to_lowercase().as_str() {
            "ctrl" | "control" => shortcut.control = true,
            "shift" => shortcut.shift = true,
            "alt" => shortcut.alt = true,
            _ => return None,
        }
        label.push(modifier);
    }

    let lower = name.to_lowercase();
    let mut label: Vec<String> = label.into_iter().map(capitalize).collect();
    if let Some((_, key, shown)) = NAMED.iter().find(|(named, ..)| *named == lower) {
        shortcut.key = char::from(*key).to_string().into();
        label.push((*shown).to_owned());
    } else if name.chars().count() == 1 {
        shortcut.key = lower.into();
        label.push(name.to_uppercase());
    } else {
        return None;
    }
    shortcut.label = label.join(" ").into();
    Some(shortcut)
}

fn capitalize(text: &str) -> String {
    let mut chars = text.chars();
    chars
        .next()
        .map(|first| first.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

/// Un tasto scritto male non blocca l'app: resta quello predefinito.
pub fn resolve(keys: &config::Shortcuts) -> ui::Shortcuts {
    let defaults = config::Shortcuts::default();
    let pick = |spec: &str, default: &str| {
        parse(spec).unwrap_or_else(|| {
            log::warn!("scorciatoia non valida: {spec:?}");
            parse(default).unwrap_or_default()
        })
    };
    ui::Shortcuts {
        search: pick(&keys.search, &defaults.search),
        play_pause: pick(&keys.play_pause, &defaults.play_pause),
        next: pick(&keys.next, &defaults.next),
        previous: pick(&keys.previous, &defaults.previous),
        queue_panel: pick(&keys.queue_panel, &defaults.queue_panel),
        add_to_queue: pick(&keys.add_to_queue, &defaults.add_to_queue),
        mini_player: pick(&keys.mini_player, &defaults.mini_player),
        shortcuts: pick(&keys.shortcuts, &defaults.shortcuts),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_modifiers_and_named_keys() {
        let next = parse("ctrl + right").unwrap();
        assert!(next.control && !next.shift && !next.alt);
        assert_eq!(next.key, char::from(Key::RightArrow).to_string());
        assert_eq!(next.label, "Ctrl →");

        let search = parse("Ctrl+K").unwrap();
        assert_eq!(search.key, "k");
        assert_eq!(search.label, "Ctrl K");

        assert_eq!(parse("?").unwrap().label, "?");
        assert_eq!(parse("Space").unwrap().key, " ");
        assert_eq!(parse("q").unwrap().label, "Q");
    }

    #[test]
    fn rejects_what_is_not_a_key() {
        for spec in ["", "Ctrl+", "Hyper+K", "Ctrl+Banana"] {
            assert!(parse(spec).is_none(), "{spec}");
        }
    }

    #[test]
    fn defaults_are_all_valid() {
        let keys = config::Shortcuts::default();
        assert_eq!(resolve(&keys).search.label, "Ctrl K");
        let broken = config::Shortcuts {
            next: "Ctrl+Banana".into(),
            ..keys
        };
        assert_eq!(resolve(&broken).next.label, "Ctrl →");
    }
}
