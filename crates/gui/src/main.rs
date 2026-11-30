// SPDX-License-Identifier: GPL-3.0-or-later

// No console window; output still reaches a parent terminal via attach_parent_console().
#![windows_subsystem = "windows"]

// Slint-generated code calls unwrap() internally.
#[allow(clippy::unwrap_used)]
mod ui {
    slint::include_modules!();
}

use slint::ComponentHandle;
use ui::AppWindow;

fn main() -> anyhow::Result<()> {
    ochre_platform::console::attach_parent_console();

    if std::env::args()
        .skip(1)
        .any(|a| a == "--version" || a == "-V")
    {
        // Not println!: a shell that does not wait for GUI apps may have closed
        // the pipe already, and println! panics on a failed write.
        use std::io::Write;
        let _ = writeln!(std::io::stdout(), "ochre-gui {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }

    let window = AppWindow::new()?;
    window.run()?;
    Ok(())
}
