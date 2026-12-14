//! Syntax highlighting (syntect with the pure Rust regex engine). Runs on
//! worker threads; the syntax definitions are loaded on first use.
use egui::Color32;
use std::sync::{Arc, OnceLock, RwLock};
use syntect::easy::HighlightLines;
use syntect::highlighting::{Theme, ThemeSet};
use syntect::parsing::{SyntaxReference, SyntaxSet};

/// (end byte offset, color) runs covering one line.
pub type Spans = Vec<(usize, Color32)>;

/// Above these sizes a file is shown without colors.
const MAX_BYTES: usize = 600_000;
const MAX_LINES: usize = 12_000;
const MAX_LINE: usize = 1_500;

fn syntaxes() -> &'static SyntaxSet {
    static SET: OnceLock<SyntaxSet> = OnceLock::new();
    SET.get_or_init(two_face::syntax::extra_newlines)
}

static ACTIVE_THEMES: OnceLock<RwLock<(Option<Arc<Theme>>, Option<Arc<Theme>>)>> =
    OnceLock::new();

fn active_themes() -> &'static RwLock<(Option<Arc<Theme>>, Option<Arc<Theme>>)> {
    ACTIVE_THEMES.get_or_init(|| RwLock::new((None, None)))
}

/// Set the active syntect themes for light and dark modes.
pub fn set_themes(light: Option<Theme>, dark: Option<Theme>) {
    if let Ok(mut guard) = active_themes().write() {
        *guard = (light.map(Arc::new), dark.map(Arc::new));
    }
}

fn default_theme(dark: bool) -> &'static Theme {
    static SET: OnceLock<ThemeSet> = OnceLock::new();
    let set = SET.get_or_init(ThemeSet::load_defaults);
    let name = if dark { "base16-ocean.dark" } else { "InspiredGitHub" };
    set.themes
        .get(name)
        .or_else(|| set.themes.values().next())
        .expect("syntect default themes are non-empty")
}

fn active_theme(dark: bool) -> Option<Arc<Theme>> {
    active_themes().read().ok().and_then(|guard| {
        if dark {
            guard.1.clone()
        } else {
            guard.0.clone()
        }
    })
}

fn syntax_for(path: &str, first_line: &str) -> Option<&'static SyntaxReference> {
    let set = syntaxes();
    let name = path.rsplit('/').next().unwrap_or(path);
    let raw_ext = name.rsplit_once('.').map_or("", |(_, e)| e).to_ascii_lowercase();
    // Map common extensions not in two-face's syntax set to close equivalents.
    let fallback_ext = match raw_ext.as_str() {
        "csproj" | "vbproj" | "fsproj" | "props" | "targets" | "config" | "xaml" | "resx" => "xml",
        "mjs" | "cjs" => "js",
        other => other,
    };
    set.find_syntax_by_extension(name)
        .or_else(|| (!raw_ext.is_empty()).then(|| set.find_syntax_by_extension(&raw_ext)).flatten())
        .or_else(|| set.find_syntax_by_extension(fallback_ext))
        .or_else(|| set.find_syntax_by_first_line(first_line))
        .filter(|s| s.name != "Plain Text")
}

/// Colors for every line (without '\n'; a trailing '\r' is ignored). None if
/// the language is unknown or the file is too big.
pub fn highlight(path: &str, lines: &[String], dark: bool) -> Option<Vec<Spans>> {
    if lines.len() > MAX_LINES || lines.iter().map(String::len).sum::<usize>() > MAX_BYTES {
        return None;
    }
    let syntax = syntax_for(path, lines.first().map_or("", String::as_str))?;
    let custom = active_theme(dark);
    let theme_ref = custom.as_deref().unwrap_or_else(|| default_theme(dark));
    highlight_lines_with_theme(syntax, lines.iter().map(String::as_str), theme_ref)
}

/// Highlight a short snippet using an explicit `syntect::highlighting::Theme`
/// (used for live theme previews).
pub fn highlight_with_theme(ext: &str, lines: &[&str], theme: &Theme) -> Option<Vec<Spans>> {
    let syntax = syntax_for(ext, lines.first().copied().unwrap_or(""))?;
    highlight_lines_with_theme(syntax, lines.iter().copied(), theme)
}

fn highlight_lines_with_theme<'a>(
    syntax: &'static SyntaxReference,
    lines: impl Iterator<Item = &'a str>,
    theme_ref: &Theme,
) -> Option<Vec<Spans>> {
    let mut state = HighlightLines::new(syntax, theme_ref);
    let mut out = Vec::new();
    let mut buffer = String::new();
    for line in lines {
        let line = line.trim_end_matches('\r');
        if line.len() > MAX_LINE {
            out.push(Spans::new());
            continue;
        }
        buffer.clear();
        buffer.push_str(line);
        buffer.push('\n');
        let mut spans = Spans::new();
        let mut end = 0;
        for (style, piece) in state.highlight_line(&buffer, syntaxes()).ok()? {
            end = (end + piece.len()).min(line.len());
            let c = style.foreground;
            let color = Color32::from_rgb(c.r, c.g, c.b);
            match spans.last_mut() {
                Some((e, last)) if *last == color => *e = end,
                _ => spans.push((end, color)),
            }
        }
        out.push(spans);
    }
    Some(out)
}
