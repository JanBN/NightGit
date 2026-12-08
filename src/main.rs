#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod azure;
mod config;
mod git;
mod github;
mod graph;
mod launcher;
mod model;
mod settings_db;
mod theme;
mod ui;

fn load_app_icon() -> Option<egui::IconData> {
    let bytes = include_bytes!("../assets/icon.png");
    let img = image::load_from_memory(bytes).ok()?.into_rgba8();
    let (width, height) = img.dimensions();
    Some(egui::IconData {
        rgba: img.into_raw(),
        width,
        height,
    })
}

fn main() -> eframe::Result {
    config::migrate_old_config();
    let mut viewport = egui::ViewportBuilder::default()
        .with_title("NightGit")
        .with_inner_size([1500.0, 920.0])
        .with_min_inner_size([900.0, 560.0]);
    if let Some(icon) = load_app_icon() {
        viewport = viewport.with_icon(std::sync::Arc::new(icon));
    }
    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };
    eframe::run_native(
        "NightGit",
        options,
        Box::new(|cc| Ok(Box::new(app::App::new(cc)))),
    )
}
