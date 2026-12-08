//! Painting lines of code: colors, changed words, horizontal scrolling.
use crate::theme::{Radius, TextSize};
use super::highlight::Spans;
use crate::theme::Palette;
use egui::text::{LayoutJob, TextFormat};
use egui::{Color32, FontId, Pos2, Rect, Sense, pos2, vec2};
use std::ops::Range;

pub const ROW: f32 = 19.0;
/// Longer lines are cut off.
pub const MAX_COLUMNS: usize = 2_000;
const TAB: &str = "    ";

pub fn font() -> FontId {
    FontId::monospace(TextSize::SM)
}

pub fn char_width(ui: &egui::Ui) -> f32 {
    ui.fonts_mut(|f| f.glyph_width(&font(), 'm'))
}

/// Width in character cells.
pub fn columns(text: &str) -> usize {
    text.chars()
        .take(MAX_COLUMNS)
        .map(|c| if c == '\t' { TAB.len() } else { 1 })
        .sum()
}

/// Lines of a file: split at '\n', without a byte order mark.
pub fn lines(data: &[u8]) -> Vec<String> {
    let text = String::from_utf8_lossy(data);
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    text.split_terminator('\n').map(str::to_string).collect()
}

/// Layout of one line. `marks` are byte ranges that get the `mark` background.
pub fn line_job(
    text: &str,
    spans: Option<&Spans>,
    marks: &[Range<usize>],
    mark: Color32,
    color: Color32,
) -> LayoutJob {
    let text = text.trim_end_matches('\r');
    let end = text.char_indices().nth(MAX_COLUMNS).map_or(text.len(), |(i, _)| i);
    let mut cuts: Vec<usize> = vec![0, end];
    cuts.extend(spans.into_iter().flatten().map(|s| s.0));
    cuts.extend(marks.iter().flat_map(|m| [m.start, m.end]));
    cuts.retain(|&c| c <= end && text.is_char_boundary(c));
    cuts.sort_unstable();
    cuts.dedup();

    let mut job = LayoutJob::default();
    job.wrap.max_width = f32::INFINITY;
    let mut next = 0;
    for pair in cuts.windows(2) {
        let (from, to) = (pair[0], pair[1]);
        let mut foreground = color;
        if let Some(spans) = spans {
            while spans.get(next).is_some_and(|s| s.0 <= from) {
                next += 1;
            }
            if let Some(s) = spans.get(next) {
                foreground = s.1;
            }
        }
        let mut format = TextFormat::simple(font(), foreground);
        if marks.iter().any(|m| m.start <= from && to <= m.end) {
            format.background = mark;
        }
        let piece = &text[from..to];
        if piece.contains('\t') {
            job.append(&piece.replace('\t', TAB), 0.0, format);
        } else {
            job.append(piece, 0.0, format);
        }
    }
    if end < text.len() {
        job.append("…", 0.0, TextFormat::simple(font(), color));
    }
    job
}

/// Paint a job vertically centred in `area`, shifted left by `offset`, clipped.
pub fn paint(ui: &egui::Ui, area: Rect, offset: f32, job: LayoutJob) {
    let painter = ui.painter().with_clip_rect(area.intersect(ui.clip_rect()));
    let galley = painter.layout_job(job);
    let pos = pos2(area.left() - offset, area.center().y - galley.size().y / 2.0);
    painter.galley(pos, galley, Color32::PLACEHOLDER);
}

/// Right aligned line number ending at `right`.
pub fn number(ui: &egui::Ui, right: Pos2, n: u32) {
    let p = Palette::of(ui);
    ui.painter().text(
        right,
        egui::Align2::RIGHT_CENTER,
        n,
        FontId::monospace(TextSize::SM),
        p.text_dim.gamma_multiply(0.75),
    );
}

/// Apply wheel / touchpad movement to a shared horizontal offset.
pub fn scroll_x(ui: &egui::Ui, area: Rect, offset: &mut f32, max: f32) {
    if ui.rect_contains_pointer(area) {
        *offset -= ui.input(|i| i.smooth_scroll_delta().x);
    }
    *offset = offset.clamp(0.0, max.max(0.0));
}

/// Thin horizontal scroll bar for [`scroll_x`]; nothing when everything fits.
pub fn scrollbar_x(ui: &mut egui::Ui, offset: &mut f32, max: f32, visible: f32) {
    if max <= 0.0 {
        return;
    }
    let p = Palette::of(ui);
    let (rect, response) =
        ui.allocate_exact_size(vec2(ui.available_width(), 10.0), Sense::click_and_drag());
    let width = (rect.width() * visible / (visible + max)).max(40.0);
    let travel = (rect.width() - width).max(1.0);
    if response.dragged() {
        *offset += response.drag_delta().x * max / travel;
    } else if response.clicked()
        && let Some(pointer) = response.interact_pointer_pos()
    {
        *offset = (pointer.x - rect.left() - width / 2.0) / travel * max;
    }
    *offset = offset.clamp(0.0, max);
    let left = rect.left() + travel * *offset / max;
    let thumb = Rect::from_min_size(pos2(left, rect.top() + 2.0), vec2(width, 6.0));
    let alpha = if response.hovered() || response.dragged() { 0.8 } else { 0.4 };
    ui.painter().rect_filled(thumb, Radius::SM, p.text_dim.gamma_multiply(alpha));
}
