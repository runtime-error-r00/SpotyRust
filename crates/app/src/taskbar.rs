//! Pulsanti Indietro, Pausa e Avanti sotto l'anteprima nella barra delle applicazioni.
//! Li disegna Windows: all'app restano quattro icone piccole e un messaggio a ogni clic.

use std::cell::RefCell;

use slint::ComponentHandle;
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, WPARAM},
        Graphics::Gdi::{CreateBitmap, DeleteObject, HGDIOBJ},
        System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance},
        UI::{
            Shell::{
                DefSubclassProc, ITaskbarList3, SetWindowSubclass, THB_FLAGS, THB_ICON,
                THB_TOOLTIP, THBF_ENABLED, THBN_CLICKED, THUMBBUTTON, TaskbarList,
            },
            WindowsAndMessaging::{
                CreateIconIndirect, GetSystemMetrics, HICON, ICONINFO, RegisterWindowMessageW,
                SM_CXSMICON, WM_COMMAND,
            },
        },
    },
    core::w,
};

use crate::ui::MainWindow;

const PREVIOUS: u32 = 0;
const TOGGLE: u32 = 1;
const NEXT: u32 = 2;

thread_local! {
    // La procedura della finestra non riceve dati nostri: lo stato sta qui, sul thread della UI.
    static BAR: RefCell<Option<Bar>> = const { RefCell::new(None) };
}

struct Bar {
    list: ITaskbarList3,
    hwnd: HWND,
    window: slint::Weak<MainWindow>,
    /// Il messaggio che Windows manda quando crea, o ricrea, il pulsante dell'app.
    created: u32,
    previous: HICON,
    play: HICON,
    pause: HICON,
    next: HICON,
    playing: bool,
}

impl Bar {
    fn buttons(&self) -> [THUMBBUTTON; 3] {
        let (icon, tip) = if self.playing {
            (self.pause, "Pausa")
        } else {
            (self.play, "Riproduci")
        };
        [
            button(PREVIOUS, self.previous, "Precedente"),
            button(TOGGLE, icon, tip),
            button(NEXT, self.next, "Successivo"),
        ]
    }
}

/// Da chiamare una volta, quando la finestra esiste.
pub fn attach(window: &MainWindow, hwnd: HWND) -> Result<(), String> {
    let text = |e: windows::core::Error| e.message();
    // SAFETY: chiamate COM e Win32 sul thread della UI, dove winit ha già avviato COM.
    unsafe {
        let list: ITaskbarList3 =
            CoCreateInstance(&TaskbarList, None, CLSCTX_INPROC_SERVER).map_err(text)?;
        list.HrInit().map_err(text)?;
        let size = GetSystemMetrics(SM_CXSMICON).clamp(16, 64) as usize;
        let bar = Bar {
            list,
            hwnd,
            window: window.as_weak(),
            created: RegisterWindowMessageW(w!("TaskbarButtonCreated")),
            previous: icon(size, &PREVIOUS_SHAPES).map_err(text)?,
            play: icon(size, &PLAY_SHAPES).map_err(text)?,
            pause: icon(size, &PAUSE_SHAPES).map_err(text)?,
            next: icon(size, &NEXT_SHAPES).map_err(text)?,
            playing: false,
        };
        if !SetWindowSubclass(hwnd, Some(procedure), 1, 0).as_bool() {
            return Err("SetWindowSubclass non riuscito".into());
        }
        // Se il pulsante esiste già va bene subito, altrimenti arriva `created`.
        let _ = bar.list.ThumbBarAddButtons(hwnd, &bar.buttons());
        BAR.with(|cell| *cell.borrow_mut() = Some(bar));
    }
    Ok(())
}

pub fn show_playing(playing: bool) {
    BAR.with(|cell| {
        let Ok(mut bar) = cell.try_borrow_mut() else {
            return;
        };
        let Some(bar) = bar.as_mut().filter(|bar| bar.playing != playing) else {
            return;
        };
        bar.playing = playing;
        // SAFETY: interfaccia e finestra restano valide finché vive l'app.
        if let Err(e) = unsafe { bar.list.ThumbBarUpdateButtons(bar.hwnd, &bar.buttons()) } {
            log::debug!("pulsanti della barra: {}", e.message());
        }
    });
}

unsafe extern "system" fn procedure(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _id: usize,
    _data: usize,
) -> LRESULT {
    if message == WM_COMMAND && (wparam.0 >> 16) as u32 & 0xffff == THBN_CLICKED {
        let command = wparam.0 as u32 & 0xffff;
        BAR.with(|cell| {
            if let Ok(bar) = cell.try_borrow()
                && let Some(bar) = bar.as_ref()
            {
                // Fuori dalla procedura della finestra: Slint non va richiamato da dentro.
                let _ = bar
                    .window
                    .upgrade_in_event_loop(move |window| match command {
                        PREVIOUS => window.invoke_previous(),
                        TOGGLE => window.invoke_toggle_play(),
                        NEXT => window.invoke_next(),
                        _ => {}
                    });
            }
        });
        return LRESULT(0);
    }
    BAR.with(|cell| {
        if let Ok(bar) = cell.try_borrow()
            && let Some(bar) = bar.as_ref()
            && message == bar.created
        {
            // Explorer riavviato: i pulsanti vanno rimessi.
            // SAFETY: come in `attach`.
            let _ = unsafe { bar.list.ThumbBarAddButtons(bar.hwnd, &bar.buttons()) };
        }
    });
    // SAFETY: passa il messaggio alla procedura di winit.
    unsafe { DefSubclassProc(hwnd, message, wparam, lparam) }
}

fn button(id: u32, icon: HICON, tip: &str) -> THUMBBUTTON {
    let mut button = THUMBBUTTON {
        dwMask: THB_ICON | THB_TOOLTIP | THB_FLAGS,
        iId: id,
        hIcon: icon,
        dwFlags: THBF_ENABLED,
        ..THUMBBUTTON::default()
    };
    for (slot, unit) in button.szTip.iter_mut().zip(tip.encode_utf16()) {
        *slot = unit;
    }
    button
}

/// Icona bianca di lato `size` dalle forme disegnate su una griglia 16×16.
unsafe fn icon(size: usize, shapes: &[&[(f32, f32)]]) -> windows::core::Result<HICON> {
    let pixels: Vec<u32> = coverage(size, shapes)
        .into_iter()
        .map(|alpha| (u32::from(alpha) << 24) | 0x00ff_ffff)
        .collect();
    let side = size as i32;
    // SAFETY: `pixels` vive fino alla fine; le bitmap vengono copiate nell'icona e poi liberate.
    unsafe {
        let color = CreateBitmap(side, side, 1, 32, Some(pixels.as_ptr().cast()));
        let mask = CreateBitmap(side, side, 1, 1, None);
        let info = ICONINFO {
            fIcon: true.into(),
            hbmMask: mask,
            hbmColor: color,
            ..ICONINFO::default()
        };
        let icon = CreateIconIndirect(&info);
        let _ = DeleteObject(HGDIOBJ(color.0));
        let _ = DeleteObject(HGDIOBJ(mask.0));
        icon
    }
}

const PLAY_SHAPES: [&[(f32, f32)]; 1] = [&[(4.5, 2.5), (13.5, 8.0), (4.5, 13.5)]];
const PAUSE_SHAPES: [&[(f32, f32)]; 2] = [
    &[(3.5, 2.5), (6.5, 2.5), (6.5, 13.5), (3.5, 13.5)],
    &[(9.5, 2.5), (12.5, 2.5), (12.5, 13.5), (9.5, 13.5)],
];
const NEXT_SHAPES: [&[(f32, f32)]; 2] = [
    &[(2.5, 2.5), (10.5, 8.0), (2.5, 13.5)],
    &[(11.0, 2.5), (13.5, 2.5), (13.5, 13.5), (11.0, 13.5)],
];
const PREVIOUS_SHAPES: [&[(f32, f32)]; 2] = [
    &[(13.5, 2.5), (13.5, 13.5), (5.5, 8.0)],
    &[(2.5, 2.5), (5.0, 2.5), (5.0, 13.5), (2.5, 13.5)],
];

/// Opacità di ogni pixel, riga per riga, campionando 4×4 punti per pixel.
/// Le forme sono poligoni convessi in senso orario.
fn coverage(size: usize, shapes: &[&[(f32, f32)]]) -> Vec<u8> {
    let scale = 16.0 / size as f32;
    let inside = |x: f32, y: f32| {
        shapes.iter().any(|shape| {
            (0..shape.len()).all(|i| {
                let (ax, ay) = shape[i];
                let (bx, by) = shape[(i + 1) % shape.len()];
                (bx - ax) * (y - ay) - (by - ay) * (x - ax) >= 0.0
            })
        })
    };
    let mut alpha = Vec::with_capacity(size * size);
    for row in 0..size {
        for column in 0..size {
            let mut hits = 0u32;
            for sy in 0..4 {
                for sx in 0..4 {
                    let x = (column as f32 + (sx as f32 + 0.5) / 4.0) * scale;
                    let y = (row as f32 + (sy as f32 + 0.5) / 4.0) * scale;
                    hits += u32::from(inside(x, y));
                }
            }
            alpha.push((hits * 255 / 16) as u8);
        }
    }
    alpha
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shapes_fill_their_middle_and_leave_corners_empty() {
        for shapes in [
            &PLAY_SHAPES[..],
            &PAUSE_SHAPES,
            &NEXT_SHAPES,
            &PREVIOUS_SHAPES,
        ] {
            let alpha = coverage(16, shapes);
            assert_eq!(alpha[0], 0);
            assert_eq!(alpha[16 * 16 - 1], 0);
            assert!(alpha.iter().filter(|&&a| a == 255).count() > 30);
        }
        // Il triangolo del play occupa il centro, la pausa lascia vuoto lo spazio tra le barre.
        assert_eq!(coverage(16, &PLAY_SHAPES)[8 * 16 + 8], 255);
        assert_eq!(coverage(16, &PAUSE_SHAPES)[8 * 16 + 8], 0);
    }
}
