//! Tasti multimediali e riquadro del sistema: SMTC su Windows, MPRIS su Linux.

use std::{cell::RefCell, ffi::c_void};

use slint::ComponentHandle;
use souvlaki::{MediaControlEvent, MediaControls, MediaMetadata, MediaPlayback, PlatformConfig};

use crate::ui::MainWindow;

/// Vuoto finché la finestra non è mostrata, o se il sistema non offre i controlli.
#[derive(Default)]
pub struct Media(RefCell<Option<MediaControls>>);

impl Media {
    /// Su Windows serve l'handle della finestra, che esiste solo dopo averla mostrata.
    pub fn attach(&self, window: &MainWindow) -> Result<(), String> {
        *self.0.borrow_mut() = Some(controls(window)?);
        #[cfg(windows)]
        if let Some(hwnd) = hwnd(window)?
            && let Err(e) = crate::taskbar::attach(window, windows::Win32::Foundation::HWND(hwnd))
        {
            // Senza i pulsanti sotto l'anteprima l'app funziona lo stesso.
            log::warn!("pulsanti della barra: {e}");
        }
        Ok(())
    }

    pub fn show_track(&self, title: &str, artist: &str, cover_url: &str) {
        self.update(|controls| {
            controls.set_metadata(MediaMetadata {
                title: Some(title),
                artist: Some(artist),
                cover_url: (!cover_url.is_empty()).then_some(cover_url),
                ..MediaMetadata::default()
            })
        });
    }

    /// `None` quando non c'è nessun brano.
    pub fn show_playback(&self, playing: Option<bool>) {
        #[cfg(windows)]
        crate::taskbar::show_playing(playing == Some(true));
        self.update(|controls| {
            controls.set_playback(match playing {
                Some(true) => MediaPlayback::Playing { progress: None },
                Some(false) => MediaPlayback::Paused { progress: None },
                None => MediaPlayback::Stopped,
            })
        });
    }

    fn update(&self, change: impl FnOnce(&mut MediaControls) -> Result<(), souvlaki::Error>) {
        if let Some(controls) = self.0.borrow_mut().as_mut()
            && let Err(e) = change(controls)
        {
            log::warn!("riquadro multimediale: {e:?}");
        }
    }
}

fn controls(window: &MainWindow) -> Result<MediaControls, String> {
    let config = PlatformConfig {
        display_name: "Oxide",
        dbus_name: "oxide",
        hwnd: hwnd(window)?,
    };
    let mut controls = MediaControls::new(config).map_err(|e| format!("{e:?}"))?;
    let weak = window.as_weak();
    // Arriva da un thread del sistema: i comandi passano dal thread della UI.
    controls
        .attach(move |event| {
            // Fallisce solo se l'app sta chiudendo.
            let _ = weak.upgrade_in_event_loop(move |window| match event {
                MediaControlEvent::Toggle => window.invoke_toggle_play(),
                MediaControlEvent::Play if !window.get_playing() => window.invoke_toggle_play(),
                MediaControlEvent::Pause | MediaControlEvent::Stop if window.get_playing() => {
                    window.invoke_toggle_play();
                }
                MediaControlEvent::Next => window.invoke_next(),
                MediaControlEvent::Previous => window.invoke_previous(),
                _ => {}
            });
        })
        .map_err(|e| format!("{e:?}"))?;
    Ok(controls)
}

#[cfg(windows)]
fn hwnd(window: &MainWindow) -> Result<Option<*mut c_void>, String> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

    let handle = window.window().window_handle();
    match handle.window_handle().map_err(|e| e.to_string())?.as_raw() {
        RawWindowHandle::Win32(win32) => Ok(Some(win32.hwnd.get() as *mut c_void)),
        _ => Err("la finestra non è una finestra Win32".into()),
    }
}

#[cfg(not(windows))]
fn hwnd(_window: &MainWindow) -> Result<Option<*mut c_void>, String> {
    Ok(None)
}
