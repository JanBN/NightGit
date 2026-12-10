//! Syntax highlighting (syntect with the pure Rust regex engine). Runs on
//! worker threads; the syntax definitions are loaded on first use.
use egui::Color32;
use std::sync::OnceLock;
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
    SET.get_or_init(SyntaxSet::load_defaults_newlines)
}

fn theme(dark: bool) -> &'static Theme {
    static SET: OnceLock<ThemeSet> = OnceLock::new();
    let set = SET.get_or_init(ThemeSet::load_defaults);
    let name = if dark { "base16-ocean.dark" } else { "InspiredGitHub" };
    set.themes
        .get(name)
        .or_else(|| set.themes.values().next())
        .expect("syntect default themes are non-empty")
}

fn syntax_for(path: &str, first_line: &str) -> Option<&'static SyntaxReference> {
    let set = syntaxes();
    let name = path.rsplit('/').next().unwrap_or(path);
    let extension = name.rsplit_once('.').map_or("", |(_, e)| e).to_ascii_lowercase();
    // Map common extensions not in syntect's default set to close equivalents.
    let extension = match extension.as_str() {
        "csproj" | "vbproj" | "fsproj" | "props" | "targets" | "config" | "xaml" | "resx" => "xml",
        "ts" | "tsx" | "jsx" | "mjs" | "cjs" => "js",
        "toml" => "yaml",
        other => other,
    };
    let name_fallback = if name.eq_ignore_ascii_case("Dockerfile") {
        "sh"
    } else {
        extension
    };
    set.find_syntax_by_extension(name)
        .or_else(|| set.find_syntax_by_extension(extension))
        .or_else(|| set.find_syntax_by_extension(name_fallback))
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
    let mut state = HighlightLines::new(syntax, theme(dark));
    let mut out = Vec::with_capacity(lines.len());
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
