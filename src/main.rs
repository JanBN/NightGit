#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod azure;
mod config;
mod git;
mod graph;
mod launcher;
mod model;
mod settings_db;
mod theme;
mod ui;

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("RustGit")
            .with_inner_size([1500.0, 920.0])
            .with_min_inner_size([900.0, 560.0]),
        ..Default::default()
    };
    eframe::run_native(
        "RustGit",
        options,
        Box::new(|cc| Ok(Box::new(app::App::new(cc)))),
    )
}
