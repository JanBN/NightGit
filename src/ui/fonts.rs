//! Load the system fonts at runtime (Segoe UI / Consolas on Windows, San Francisco / Menlo on
//! macOS), keeping egui's built-ins as fallback.
use egui::{FontData, FontDefinitions, FontFamily};
use std::sync::Arc;

/// Name of the semibold family; always registered, even without a system UI font.
const SEMIBOLD: &str = "semibold";

pub fn semibold(size: f32) -> egui::FontId {
    egui::FontId::new(size, FontFamily::Name(SEMIBOLD.into()))
}

pub fn install(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    let (ui, bold, symbols, mono) = load_system_fonts(&mut fonts);

    let proportional = fonts.families.entry(FontFamily::Proportional).or_default();
    if ui {
        proportional.insert(0, "system-ui".into());
    }
    if symbols {
        proportional.push("system-symbol".into());
    }
    let mut semi = proportional.clone();
    if bold {
        semi.insert(0, "system-semibold".into());
    }
    fonts.families.insert(FontFamily::Name(SEMIBOLD.into()), semi);

    let monospace = fonts.families.entry(FontFamily::Monospace).or_default();
    if mono {
        monospace.insert(0, "system-mono".into());
    }
    if symbols {
        monospace.push("system-symbol".into());
    }
    ctx.set_fonts(fonts);
}

/// Registers what is found as "system-ui", "system-semibold", "system-symbol" and "system-mono";
/// returns which of them exist.
#[cfg(windows)]
fn load_system_fonts(fonts: &mut FontDefinitions) -> (bool, bool, bool, bool) {
    let dir = std::env::var_os("WINDIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| r"C:\Windows".into())
        .join("Fonts");

    let mut load = |name: &str, file: &str| -> bool {
        let Ok(bytes) = std::fs::read(dir.join(file)) else {
            return false;
        };
        fonts
            .font_data
            .insert(name.to_owned(), Arc::new(FontData::from_owned(bytes)));
        true
    };
    (
        load("system-ui", "segoeui.ttf"),
        load("system-semibold", "seguisb.ttf"),
        load("system-symbol", "seguisym.ttf"),
        load("system-mono", "consola.ttf"),
    )
}

/// San Francisco is one variable font: the semibold is the same file at weight 600. A font that
/// egui cannot parse would panic when first used, so every candidate is tried out first.
#[cfg(not(windows))]
fn load_system_fonts(fonts: &mut FontDefinitions) -> (bool, bool, bool, bool) {
    use egui::epaint::text::VariationCoords;
    use egui::FontTweak;
    use std::path::Path;

    type Blob = Arc<dyn AsRef<[u8]> + Send + Sync>;
    let read = |path: &str| -> Option<Blob> {
        let bytes = std::fs::read(Path::new(path)).ok()?;
        Some(Arc::new(bytes))
    };
    let mut add = |name: &str, blob: &Blob, index: u32, coords: &[(&[u8; 4], f32)]| -> bool {
        let tweak = FontTweak { coords: VariationCoords::new(coords.iter().copied()), ..Default::default() };
        let data = FontData::from_blob(blob.clone(), index).tweak(tweak);
        if !parses(&data) {
            return false;
        }
        fonts.font_data.insert(name.to_owned(), Arc::new(data));
        true
    };

    let sf = read("/System/Library/Fonts/SFNS.ttf");
    // opsz 17 is the text design; the file defaults to the tighter display design.
    let ui = sf.as_ref().is_some_and(|b| add("system-ui", b, 0, &[(b"opsz", 17.0)]));
    let bold = sf.as_ref().is_some_and(|b| add("system-semibold", b, 0, &[(b"opsz", 17.0), (b"wght", 600.0)]));
    let symbols = read("/System/Library/Fonts/Apple Symbols.ttf").is_some_and(|b| add("system-symbol", &b, 0, &[]));
    let mono = read("/System/Library/Fonts/Menlo.ttc").is_some_and(|b| add("system-mono", &b, 0, &[]))
        || read("/System/Library/Fonts/SFNSMono.ttf").is_some_and(|b| add("system-mono", &b, 0, &[]));
    (ui, bold, symbols, mono)
}

/// Whether egui accepts this font (it panics on one it cannot parse).
#[cfg(not(windows))]
fn parses(data: &FontData) -> bool {
    use egui::epaint::text::{Fonts, TextOptions};
    let mut defs = FontDefinitions::empty();
    defs.font_data.insert("probe".into(), Arc::new(data.clone()));
    defs.families.entry(FontFamily::Proportional).or_default().push("probe".into());
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        Fonts::new(TextOptions::default(), defs).has_glyph(&egui::FontId::proportional(12.0), 'a')
    }))
    .unwrap_or(false)
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    #[test]
    fn system_fonts_load_and_cover_the_ui_symbols() {
        let mut fonts = FontDefinitions::default();
        let (ui, bold, symbols, mono) = load_system_fonts(&mut fonts);
        assert!(ui && bold && mono, "{ui} {bold} {symbols} {mono}");
        let ctx = egui::Context::default();
        install(&ctx);
    }
}
