// SPDX-License-Identifier: AGPL-3.0-or-later
mod app;
mod bridge;

fn main() -> eframe::Result {
    let options = eframe::NativeOptions::default();
    eframe::run_native(
        "Freeborn",
        options,
        Box::new(|cc| Ok(Box::new(app::FreebornApp::new(cc)))),
    )
}
