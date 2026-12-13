// Su Windows, in release, evita la finestra della console dietro l'app.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use slint::ComponentHandle;

/// Codice generato da Slint: i nostri lint non si applicano.
mod ui {
    #![allow(clippy::unwrap_used)]
    slint::include_modules!();
}

fn main() -> Result<(), slint::PlatformError> {
    ui::MainWindow::new()?.run()
}
