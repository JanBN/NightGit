//! Small painted widgets. Icons are drawn with the painter so they never depend on font glyphs.
use crate::theme::{FILTER_ACTIVE, Palette, Radius, Space, TextSize};
use crate::model::{ChangeKind, FileChange};
use egui::text::{LayoutJob, TextFormat, TextWrapping};
use egui::{
    Color32, CursorIcon, FontId, Painter, Pos2, Rect, Response, Sense, Shape, Stroke, StrokeKind,
    Ui, pos2, vec2,
};
use std::borrow::Cow;

#[derive(Clone, Copy)]
pub enum Icon {
    Plus,
    Minus,
    Discard,
    Refresh,
    Folder,
    Close,
    Sun,
    Moon,
    ThemeSystem,
    Theme,
    Fetch,
    Pull,
    Push,
    Publish,
    Stash,
    More,
    ChevronDown,
    ChevronRight,
    Tree,
    List,
    Search,
    GoToFile,
    Sort,
    Settings,
    Branch,
    Commit,
    Warning,
    Changes,
    Terminal,
    ArrowLeft,
    ArrowRight,
    ArrowUp,
    ArrowDown,
    ChevronUp,
    External,
}

/// Paint an icon centred in `rect` (designed on a 16x16 grid).
pub fn paint_icon(painter: &Painter, rect: Rect, icon: Icon, color: Color32) {
    let c = rect.center();
    let s = Stroke::new(1.4, color);
    let at = |x: f32, y: f32| pos2(c.x + x, c.y + y);
    let line = |points: &[(f32, f32)]| {
        painter.add(Shape::line(points.iter().map(|&(x, y)| at(x, y)).collect(), s));
    };
    // Arc in degrees, clockwise on screen.
    let arc = |cx: f32, cy: f32, radius: f32, from: f32, to: f32| {
        let points: Vec<Pos2> = (0..=24)
            .map(|i| {
                let a = (from + (to - from) * i as f32 / 24.0).to_radians();
                at(cx + radius * a.cos(), cy + radius * a.sin())
            })
            .collect();
        painter.add(Shape::line(points, s));
    };
    match icon {
        Icon::Plus => {
            line(&[(-4.5, 0.0), (4.5, 0.0)]);
            line(&[(0.0, -4.5), (0.0, 4.5)]);
        }
        Icon::Minus => line(&[(-4.5, 0.0), (4.5, 0.0)]),
        Icon::Close => {
            line(&[(-4.0, -4.0), (4.0, 4.0)]);
            line(&[(4.0, -4.0), (-4.0, 4.0)]);
        }
        Icon::Discard => {
            // "Undo" arrow.
            line(&[(-2.0, -5.5), (-5.0, -2.5), (-2.0, 0.5)]);
            line(&[(-5.0, -2.5), (1.5, -2.5)]);
            arc(1.5, 1.25, 3.75, -90.0, 90.0);
            line(&[(1.5, 5.0), (-2.0, 5.0)]);
        }
        Icon::Refresh => {
            arc(0.0, 0.0, 5.0, -30.0, 270.0);
            line(&[(4.8, -6.0), (4.8, -2.0), (0.8, -2.0)]);
        }
        Icon::Folder => line(&[
            (-6.0, -4.5),
            (-1.5, -4.5),
            (0.5, -2.5),
            (6.0, -2.5),
            (6.0, 4.5),
            (-6.0, 4.5),
            (-6.0, -4.5),
        ]),
        Icon::Sun => {
            painter.circle_stroke(c, 3.0, s);
            for i in 0..8 {
                let a = (45.0 * i as f32).to_radians();
                line(&[(5.0 * a.cos(), 5.0 * a.sin()), (7.0 * a.cos(), 7.0 * a.sin())]);
            }
        }
        Icon::Moon => {
            arc(0.0, 0.0, 5.5, 20.0, 250.0);
            arc(3.6, -3.6, 5.1, 66.0, 204.0);
        }
        Icon::ThemeSystem => {
            let r = 5.5;
            painter.circle_stroke(c, r, s);
            let half: Vec<Pos2> = (0..=16)
                .map(|i| {
                    let a = (90.0 + 180.0 * i as f32 / 16.0).to_radians();
                    at(r * a.cos(), r * a.sin())
                })
                .collect();
            painter.add(Shape::convex_polygon(half, color, Stroke::NONE));
        }
        Icon::Theme => {
            painter.circle_stroke(c, 6.0, s);
            painter.circle_filled(at(-2.2, -1.8), 1.3, color);
            painter.circle_filled(at(2.0, -2.0), 1.3, color);
            painter.circle_filled(at(-2.2, 2.0), 1.3, color);
            painter.circle_filled(at(2.2, 2.0), 1.6, color);
        }
        Icon::Fetch => {
            line(&[(0.0, -6.0), (0.0, 2.0)]);
            line(&[(-3.5, -1.5), (0.0, 2.0), (3.5, -1.5)]);
            painter.circle_filled(at(0.0, 5.5), 1.4, color);
        }
        Icon::Pull => {
            line(&[(0.0, -6.0), (0.0, 2.5)]);
            line(&[(-3.5, -1.0), (0.0, 2.5), (3.5, -1.0)]);
            line(&[(-5.0, 5.5), (5.0, 5.5)]);
        }
        Icon::Push => {
            line(&[(0.0, 6.0), (0.0, -2.5)]);
            line(&[(-3.5, 1.0), (0.0, -2.5), (3.5, 1.0)]);
            line(&[(-5.0, -5.5), (5.0, -5.5)]);
        }
        Icon::Publish => {
            // Cloud outline with an upward arrow in the center.
            arc(-3.8, 1.0, 2.2, 90.0, 285.0);
            arc(0.0, -1.2, 3.2, 180.0, 360.0);
            arc(3.8, 1.0, 2.2, 255.0, 450.0);
            line(&[(-3.8, 3.2), (-2.2, 3.2)]);
            line(&[(2.2, 3.2), (3.8, 3.2)]);
            line(&[(0.0, 5.5), (0.0, -0.5)]);
            line(&[(-2.5, 2.0), (0.0, -0.5), (2.5, 2.0)]);
        }
        Icon::More => {
            for x in [-5.0, 0.0, 5.0] {
                painter.circle_filled(at(x, 0.0), 1.4, color);
            }
        }
        Icon::ChevronDown => line(&[(-4.0, -2.0), (0.0, 2.0), (4.0, -2.0)]),
        Icon::ChevronRight => line(&[(-2.0, -4.0), (2.0, 0.0), (-2.0, 4.0)]),
        Icon::ChevronUp => line(&[(-4.0, 2.0), (0.0, -2.0), (4.0, 2.0)]),
        Icon::ArrowLeft => {
            line(&[(5.0, 0.0), (-5.0, 0.0)]);
            line(&[(-1.0, -4.0), (-5.0, 0.0), (-1.0, 4.0)]);
        }
        Icon::ArrowRight => {
            line(&[(-5.0, 0.0), (5.0, 0.0)]);
            line(&[(1.0, -4.0), (5.0, 0.0), (1.0, 4.0)]);
        }
        Icon::ArrowUp => {
            line(&[(0.0, 5.0), (0.0, -5.0)]);
            line(&[(-4.0, -1.0), (0.0, -5.0), (4.0, -1.0)]);
        }
        Icon::ArrowDown => {
            line(&[(0.0, -5.0), (0.0, 5.0)]);
            line(&[(-4.0, 1.0), (0.0, 5.0), (4.0, 1.0)]);
        }
        Icon::External => {
            line(&[(-3.5, 3.5), (3.5, -3.5)]);
            line(&[(-1.5, -3.5), (3.5, -3.5), (3.5, 1.5)]);
        }
        Icon::List => {
            for y in [-4.0, 0.0, 4.0] {
                line(&[(-5.5, y), (5.5, y)]);
            }
        }
        Icon::Search => {
            painter.circle_stroke(at(-1.2, -1.2), 3.8, s);
            line(&[(1.5, 1.5), (5.5, 5.5)]);
        }
        Icon::Tree => {
            line(&[(-5.5, -4.5), (5.5, -4.5)]);
            line(&[(-4.0, -4.5), (-4.0, 4.5), (-1.0, 4.5)]);
            line(&[(-4.0, 0.0), (-1.0, 0.0)]);
            line(&[(1.0, 0.0), (5.5, 0.0)]);
            line(&[(1.0, 4.5), (5.5, 4.5)]);
        }
        Icon::GoToFile => {
            line(&[(-1.0, -5.5), (-4.5, -5.5), (-4.5, 5.5), (4.5, 5.5), (4.5, 1.0)]);
            line(&[(1.0, -5.5), (5.0, -5.5), (5.0, -1.5)]);
            line(&[(5.0, -5.5), (0.0, -0.5)]);
        }
        Icon::Stash => {
            line(&[(-6.0, -4.5), (6.0, -4.5), (6.0, -1.5), (-6.0, -1.5), (-6.0, -4.5)]);
            line(&[(-5.0, -1.5), (-5.0, 5.0), (5.0, 5.0), (5.0, -1.5)]);
            line(&[(-2.0, 1.5), (2.0, 1.5)]);
        }
        Icon::Sort => {
            line(&[(-5.5, -4.0), (5.5, -4.0)]);
            line(&[(-5.5, 0.0), (2.5, 0.0)]);
            line(&[(-5.5, 4.0), (-0.5, 4.0)]);
        }
        Icon::Settings => {
            painter.circle_stroke(c, 2.0, s);
            let mut points = Vec::with_capacity(32);
            for i in 0..8 {
                let base = (45.0 * i as f32).to_radians();
                for (offset, radius) in [(-11.0_f32, 4.2), (-8.0, 6.2), (8.0, 6.2), (11.0, 4.2)] {
                    let a = base + offset.to_radians();
                    points.push(at(radius * a.cos(), radius * a.sin()));
                }
            }
            painter.add(Shape::closed_line(points, s));
        }
        Icon::Branch => {
            painter.circle_stroke(at(-2.5, -3.5), 1.5, s);
            painter.circle_stroke(at(-2.5, 3.5), 1.5, s);
            painter.circle_stroke(at(3.0, -1.5), 1.5, s);
            line(&[(-2.5, -2.0), (-2.5, 2.0)]);
            line(&[(-2.5, 2.0), (1.0, 2.0), (3.0, 0.0)]);
        }
        Icon::Commit => {
            painter.circle_stroke(c, 2.5, s);
            line(&[(0.0, -5.5), (0.0, -2.5)]);
            line(&[(0.0, 2.5), (0.0, 5.5)]);
        }
        Icon::Warning => {
            painter.add(Shape::closed_line(
                vec![at(0.0, -5.0), at(5.5, 4.5), at(-5.5, 4.5)],
                s,
            ));
            line(&[(0.0, -1.5), (0.0, 1.3)]);
            painter.circle_filled(at(0.0, 3.0), 0.85, color);
        }
        Icon::Changes => {
            line(&[(-2.8, -2.0), (2.8, -2.0)]);
            line(&[(0.0, -4.8), (0.0, 0.8)]);
            line(&[(-2.8, 3.5), (2.8, 3.5)]);
        }
        Icon::Terminal => {
            painter.add(Shape::closed_line(
                vec![at(-5.5, -4.0), at(5.5, -4.0), at(5.5, 4.0), at(-5.5, 4.0)],
                s,
            ));
            line(&[(-3.2, -1.6), (-1.0, 0.0), (-3.2, 1.6)]);
            line(&[(0.2, 1.8), (3.2, 1.8)]);
        }
    }
}

/// Five-pointed star, filled for favorites.
pub fn paint_star(painter: &Painter, center: Pos2, radius: f32, color: Color32, filled: bool) {
    let points: Vec<Pos2> = (0..10)
        .map(|i| {
            let a = (-90.0 + 36.0 * i as f32).to_radians();
            let r = if i % 2 == 0 { radius } else { radius * 0.45 };
            center + vec2(r * a.cos(), r * a.sin())
        })
        .collect();
    if filled {
        // A star is concave: fill it as a fan of triangles around the centre.
        for i in 0..10 {
            painter.add(Shape::convex_polygon(
                vec![center, points[i], points[(i + 1) % 10]],
                color,
                Stroke::NONE,
            ));
        }
    } else {
        painter.add(Shape::closed_line(points, Stroke::new(1.2, color)));
    }
}

/// Make the buttons added to `ui` from here on tertiary: no fill or frame until hovered.
/// Only for areas without text fields or checkboxes, which share these visuals.
pub fn ghost(ui: &mut Ui) {
    let inactive = &mut ui.visuals_mut().widgets.inactive;
    inactive.weak_bg_fill = Color32::TRANSPARENT;
    inactive.bg_stroke = Stroke::NONE;
}

/// A button with a painted icon before or after its text.
fn with_icon(ui: &mut Ui, text: egui::WidgetText, icon: Icon, leading: bool, small: bool) -> Response {
    let slot = egui::IdSalt::new("button-icon");
    let atom = egui::Atom::custom(slot, vec2(10.0, 10.0));
    let mut button = if leading {
        egui::Button::new((atom, text))
    } else {
        egui::Button::new((text, atom))
    };
    if small {
        button = button.small();
    }
    let result = button.atom_ui(ui);
    if let Some(rect) = result.rect(slot) {
        let color = Palette::of(ui).text_dim;
        paint_icon(ui.painter(), rect, icon, color);
    }
    result.response
}

/// Button that opens a menu.
pub fn dropdown_button(ui: &mut Ui, text: impl Into<egui::WidgetText>) -> Response {
    with_icon(ui, text.into(), Icon::ChevronDown, false, false)
}

pub fn dropdown_small(ui: &mut Ui, text: impl Into<egui::WidgetText>) -> Response {
    with_icon(ui, text.into(), Icon::ChevronDown, false, true)
}

/// Button that leaves the application.
pub fn external_button(ui: &mut Ui, text: impl Into<egui::WidgetText>) -> Response {
    with_icon(ui, text.into(), Icon::External, false, false)
}

pub fn external_small(ui: &mut Ui, text: impl Into<egui::WidgetText>) -> Response {
    with_icon(ui, text.into(), Icon::External, false, true)
}

/// Button with a direction arrow on the given side.
pub fn arrow_button(ui: &mut Ui, text: &str, icon: Icon, leading: bool) -> Response {
    with_icon(ui, text.into(), icon, leading, false)
}

/// Hand cursor over something that reacts to a click. Disabled widgets keep the arrow.
pub trait Pointer {
    fn pointer(self) -> Self;
}

impl Pointer for Response {
    fn pointer(self) -> Self {
        self.on_hover_cursor(CursorIcon::PointingHand)
    }
}

/// Square frameless button showing an icon.
pub fn icon_button(ui: &mut Ui, icon: Icon, tooltip: &str) -> Response {
    let sz = crate::theme::metrics(ui).icon_btn_size;
    let (rect, response) = ui.allocate_exact_size(vec2(sz, sz), Sense::click());
    paint_icon_button(ui, rect, response, icon, tooltip)
}

/// Same as [`icon_button`], at an explicit position (for hover actions inside list rows).
pub fn icon_button_at(ui: &mut Ui, rect: Rect, id: egui::Id, icon: Icon, tooltip: &str) -> Response {
    let response = ui.interact(rect, id, Sense::click());
    paint_icon_button(ui, rect, response, icon, tooltip)
}

fn paint_icon_button(ui: &Ui, rect: Rect, response: Response, icon: Icon, tooltip: &str) -> Response {
    let p = Palette::of(ui);
    let enabled = ui.is_enabled();
    if enabled && response.hovered() {
        ui.painter().rect_filled(rect, Radius::MD, p.hover);
        ui.painter().rect_stroke(rect, Radius::MD, Stroke::new(1.0, p.border), StrokeKind::Inside);
    }
    let color = if enabled { p.text } else { p.text_dim.gamma_multiply(0.5) };
    paint_icon(ui.painter(), rect, icon, color);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, tooltip));
    response.pointer().on_hover_text(tooltip)
}

/// Bordered button with icon, label and an optional count.
pub fn tool_button(
    ui: &mut Ui,
    width: f32,
    icon: Icon,
    label: &str,
    count: u32,
    busy: bool,
) -> Response {
    let h = crate::theme::metrics(ui).toolbar_height;
    let (rect, response) = ui.allocate_exact_size(vec2(width, h), Sense::click());
    let p = Palette::of(ui);
    let enabled = ui.is_enabled();
    let visuals = if enabled {
        *ui.style().interact(&response)
    } else {
        ui.visuals().widgets.inactive
    };
    if count > 0 || (enabled && response.hovered()) {
        ui.painter().rect(
            rect,
            visuals.corner_radius,
            visuals.weak_bg_fill,
            visuals.bg_stroke,
            StrokeKind::Inside,
        );
    }
    let color = if enabled { p.text } else { p.text_dim.gamma_multiply(0.6) };
    let text = if count > 0 { format!("{label} {count}") } else { label.to_owned() };
    let galley = ui.painter().layout_no_wrap(text, FontId::proportional(TextSize::SM), color);
    let icon_width = 18.0;
    // Drop the label when the panel is too narrow for it.
    let show_label = galley.size().x + icon_width + 6.0 <= width;
    let total = if show_label { icon_width + galley.size().x } else { 14.0 };
    let left = rect.center().x - total / 2.0;
    let icon_rect = Rect::from_center_size(pos2(left + 7.0, rect.center().y), vec2(16.0, 16.0));
    if busy {
        egui::Spinner::new().paint_at(ui, icon_rect.shrink(1.0));
    } else {
        let tint = if count > 0 && enabled { p.accent } else { color };
        paint_icon(ui.painter(), icon_rect, icon, tint);
    }
    if show_label {
        let pos = pos2(left + icon_width, rect.center().y - galley.size().y / 2.0);
        ui.painter().galley(pos, galley, color);
    }
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, label));
    if enabled { response.on_hover_cursor(CursorIcon::PointingHand) } else { response }
}

/// Filled accent button.
pub fn primary_button(ui: &mut Ui, text: &str, width: f32) -> Response {
    let p = Palette::of(ui);
    let h = (crate::theme::metrics(ui).interact_y + 2.0).max(24.0);
    ui.add(
        egui::Button::new(
            egui::RichText::new(text)
                .color(p.accent_text)
                .font(crate::ui::fonts::semibold(TextSize::MD)),
        )
        .fill(p.accent_fill)
        .stroke(Stroke::new(1.0, p.accent.gamma_multiply(0.5)))
        .corner_radius(Radius::MD)
        .min_size(vec2(width, h)),
    )
}

/// Layout job of styled segments, truncated with an ellipsis at `max_width`.
pub fn elided(max_width: f32, parts: &[(&str, FontId, Color32)]) -> LayoutJob {
    let mut job = LayoutJob::default();
    for (text, font, color) in parts {
        job.append(text, 0.0, TextFormat::simple(font.clone(), *color));
    }
    job.wrap = TextWrapping {
        max_width: max_width.max(0.0),
        max_rows: 1,
        break_anywhere: true,
        ..Default::default()
    };
    job
}

/// A label of styled segments that never exceeds the available width.
pub fn elided_label(ui: &mut Ui, parts: &[(&str, FontId, Color32)]) -> Response {
    let galley = ui.painter().layout_job(elided(ui.available_width(), parts));
    let (rect, response) = ui.allocate_exact_size(galley.size(), Sense::hover());
    ui.painter().galley(rect.min, galley, Color32::PLACEHOLDER);
    response
}

/// Paint one truncated line vertically centred on `left_center`.
pub fn text_line(
    painter: &Painter,
    left_center: Pos2,
    max_width: f32,
    parts: &[(&str, FontId, Color32)],
) {
    let galley = painter.layout_job(elided(max_width, parts));
    let pos = pos2(left_center.x, left_center.y - galley.size().y / 2.0);
    painter.galley(pos, galley, Color32::PLACEHOLDER);
}

/// Paint a crisp, thick vertical arrow centered at `center`.
pub fn paint_arrow(
    painter: &Painter,
    center: Pos2,
    up: bool,
    size: f32,
    stroke_w: f32,
    color: Color32,
) {
    let s = Stroke::new(stroke_w, color);
    let h = size * 0.5;
    let w = size * 0.38;
    let (tip_y, tail_y, head_y) = if up {
        (center.y - h, center.y + h, center.y - h + w)
    } else {
        (center.y + h, center.y - h, center.y + h - w)
    };
    painter.line_segment([pos2(center.x, tail_y), pos2(center.x, tip_y)], s);
    painter.add(Shape::line(
        vec![
            pos2(center.x - w, head_y),
            pos2(center.x, tip_y),
            pos2(center.x + w, head_y),
        ],
        s,
    ));
}

/// Rounded counter pill whose right edge is at `right`; returns its width.
pub fn badge(
    painter: &Painter,
    right: f32,
    center_y: f32,
    text: &str,
    fill: Color32,
    fg: Color32,
) -> f32 {
    let galley = painter.layout_no_wrap(text.to_owned(), crate::ui::fonts::semibold(TextSize::XS), fg);
    let width = (galley.size().x + 12.0).max(19.0);
    let rect = Rect::from_min_size(pos2(right - width, center_y - 8.5), vec2(width, 17.0));
    painter.rect_filled(rect, 8.5, fill);
    painter.galley(rect.center() - galley.size() / 2.0, galley, fg);
    width
}

/// Rounded sync pill (`ahead` / `behind`) with bigger, thicker vector arrows; right edge at `right`.
pub fn sync_badge(
    painter: &Painter,
    right: f32,
    center_y: f32,
    ahead: usize,
    behind: usize,
    fill: Color32,
    fg: Color32,
) -> f32 {
    let font = crate::ui::fonts::semibold(TextSize::XS);
    let ahead_g = (ahead > 0).then(|| painter.layout_no_wrap(ahead.to_string(), font.clone(), fg));
    let behind_g = (behind > 0).then(|| painter.layout_no_wrap(behind.to_string(), font, fg));
    let arrow_w = 8.0;
    let arrow_gap = 2.5;
    let pair_gap = 5.0;
    let mut content_w = 0.0;
    if let Some(g) = &ahead_g {
        content_w += arrow_w + arrow_gap + g.size().x;
    }
    if let Some(g) = &behind_g {
        if content_w > 0.0 {
            content_w += pair_gap;
        }
        content_w += arrow_w + arrow_gap + g.size().x;
    }
    let width = (content_w + 12.0).max(19.0);
    let rect = Rect::from_min_size(pos2(right - width, center_y - 8.5), vec2(width, 17.0));
    painter.rect_filled(rect, 8.5, fill);
    let mut x = rect.center().x - content_w * 0.5;
    if let Some(g) = ahead_g {
        paint_arrow(painter, pos2(x + arrow_w * 0.5, rect.center().y), true, 9.5, 1.8, fg);
        x += arrow_w + arrow_gap;
        let w = g.size().x;
        painter.galley(pos2(x, rect.center().y - g.size().y * 0.5), g, fg);
        x += w + pair_gap;
    }
    if let Some(g) = behind_g {
        paint_arrow(painter, pos2(x + arrow_w * 0.5, rect.center().y), false, 9.5, 1.8, fg);
        x += arrow_w + arrow_gap;
        painter.galley(pos2(x, rect.center().y - g.size().y * 0.5), g, fg);
    }
    width
}

pub fn kind_color(p: &Palette, kind: ChangeKind) -> Color32 {
    match kind {
        ChangeKind::Modified | ChangeKind::TypeChanged => p.modified,
        ChangeKind::Added | ChangeKind::Untracked | ChangeKind::Copied => p.added,
        ChangeKind::Deleted => p.deleted,
        ChangeKind::Renamed => p.accent,
        ChangeKind::Conflicted => p.conflict,
    }
}

/// `("dir/sub", "file.rs")`
pub fn split_path(path: &str) -> (&str, &str) {
    let path = path.trim_end_matches('/');
    match path.rsplit_once('/') {
        Some((dir, name)) => (dir, name),
        None => ("", path),
    }
}

/// File row content: name, dimmed directory and the colored status letter at the right.
pub fn file_row(ui: &Ui, rect: Rect, change: &FileChange, reserved_right: f32) {
    let p = Palette::of(ui);
    let (dir, name) = split_path(&change.path);
    let y = rect.center().y;
    ui.painter().text(
        pos2(rect.right() - 12.0, y),
        egui::Align2::CENTER_CENTER,
        change.kind.letter(),
        crate::ui::fonts::semibold(TextSize::SM),
        kind_color(&p, change.kind),
    );
    let deleted = change.kind == ChangeKind::Deleted;
    let name_color = if deleted { p.text_dim } else { p.text };
    let mut name_format = TextFormat::simple(FontId::proportional(TextSize::MD), name_color);
    if deleted {
        name_format.strikethrough = Stroke::new(1.0, p.text_dim);
    }
    let mut job = elided(rect.width() - 34.0 - reserved_right, &[]);
    job.append(name, 0.0, name_format);
    job.append(dir, 7.0, TextFormat::simple(FontId::proportional(TextSize::SM), p.text_dim));
    let galley = ui.painter().layout_job(job);
    ui.painter().galley(
        pos2(rect.left() + 10.0, y - galley.size().y / 2.0),
        galley,
        p.text,
    );
}

/// Centred title + explanation for empty panels.
pub fn empty_state(ui: &mut Ui, title: &str, text: &str) {
    let p = Palette::of(ui);
    ui.vertical_centered(|ui| {
        ui.add_space((ui.available_height() * 0.3).min(160.0));
        ui.label(egui::RichText::new(title).font(crate::ui::fonts::semibold(TextSize::LG)));
        ui.add_space(2.0);
        ui.add(egui::Label::new(egui::RichText::new(text).color(p.text_dim)).wrap());
    });
}

/// Thin scrollbar of the tab rows, visible only while the mouse is over them.
pub fn tab_scroll_style() -> egui::style::ScrollStyle {
    egui::style::ScrollStyle {
        bar_width: 5.0,
        floating_width: 3.0,
        bar_inner_margin: 0.0,
        bar_outer_margin: 1.0,
        ..egui::style::ScrollStyle::floating()
    }
}

/// Rounded repository tab strip with `<` `>` buttons and a thin scrollbar. Returns the visible area of the tabs.
pub fn tab_strip(ui: &mut Ui, id_salt: &str, width: f32, add_tabs: impl FnOnce(&mut Ui)) -> Rect {
    let p = Palette::of(ui);
    let tab_h = crate::theme::metrics(ui).tab_height;
    let ctx = ui.ctx().clone();
    let bar_radius = egui::CornerRadius::same(Radius::LG as u8);
    let button_w = 26.0;
    let scroll_step = 160.0;

    let (bar, _) = ui.allocate_exact_size(vec2(width, tab_h), Sense::hover());
    ui.painter().rect_filled(bar, bar_radius, p.panel_bg);

    // Last frame's scroll state tells which of the buttons have somewhere to go.
    let key = ui.make_persistent_id(id_salt);
    let content_key = key.with("content_w");
    let offset_x = ctx
        .data_mut(|d| d.get_temp::<egui::Id>(key))
        .and_then(|id| egui::scroll_area::State::load(&ctx, id))
        .map_or(0.0, |state| state.clamped_offset().x);
    let content_w: f32 = ctx.data_mut(|d| d.get_temp(content_key).unwrap_or(0.0));
    let viewport_w = (width - button_w * 2.0 - 2.0).max(40.0);

    let left = Rect::from_min_size(bar.min, vec2(button_w, tab_h));
    let right = Rect::from_min_size(
        pos2(bar.right() - button_w, bar.top()),
        vec2(button_w, tab_h),
    );
    let mut delta = 0.0;
    for (rect, direction, enabled) in [
        (left, -1.0, offset_x > 0.5),
        (right, 1.0, offset_x < (content_w - viewport_w).max(0.0) - 0.5),
    ] {
        let response = ui
            .interact(rect, key.with(("scroll", direction > 0.0)), Sense::click())
            .on_hover_cursor(if enabled { CursorIcon::PointingHand } else { CursorIcon::Default })
            .on_hover_text(if direction < 0.0 { "Scroll tabs left" } else { "Scroll tabs right" });
        let hovered = enabled && response.hovered();
        if hovered {
            let corners = if direction < 0.0 {
                egui::CornerRadius { nw: 8, sw: 8, ne: 0, se: 0 }
            } else {
                egui::CornerRadius { nw: 0, sw: 0, ne: 8, se: 8 }
            };
            ui.painter().rect_filled(rect, corners, p.hover);
        }
        let color = if !enabled {
            p.text_dim.gamma_multiply(0.35)
        } else if hovered {
            p.text
        } else {
            p.text_dim
        };
        paint_chevron(ui.painter(), rect.center(), direction, color);
        let edge = if direction < 0.0 { rect.right() } else { rect.left() };
        ui.painter().vline(edge, bar.y_range(), Stroke::new(1.0, p.border));
        if enabled && response.clicked() {
            delta = -direction * scroll_step;
        }
    }

    let middle = Rect::from_min_size(
        pos2(left.right() + 1.0, bar.top()),
        vec2(viewport_w, tab_h),
    );
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(middle)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    child.set_clip_rect(middle.intersect(ui.clip_rect()));
    child.spacing_mut().scroll = tab_scroll_style();
    let output = egui::ScrollArea::horizontal()
        .id_salt(id_salt)
        .show(&mut child, |ui| {
            if delta != 0.0 {
                ui.scroll_with_delta(vec2(delta, 0.0));
            }
            // A vertical mouse wheel scrolls the tabs sideways.
            if ui.rect_contains_pointer(middle) {
                let dy = ui.input(|i| i.smooth_scroll_delta.y);
                if dy.abs() > 0.0 {
                    ui.scroll_with_delta(vec2(dy, 0.0));
                }
            }
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                add_tabs(ui);
            });
        });
    ctx.data_mut(|d| {
        d.insert_temp(key, output.id);
        d.insert_temp(content_key, output.content_size.x);
    });

    // The border goes on top so the tab fills stay framed.
    ui.painter().rect_stroke(bar, bar_radius, Stroke::new(1.0, p.border), StrokeKind::Inside);
    output.inner_rect
}

/// `<` (`direction = -1.0`) or `>` (`direction = 1.0`) centered at `c`.
fn paint_chevron(painter: &Painter, c: Pos2, direction: f32, color: Color32) {
    let dx = 2.5 * direction;
    let dy = 3.5;
    let stroke = Stroke::new(1.4, color);
    painter.line_segment([pos2(c.x - dx, c.y - dy), pos2(c.x + dx, c.y)], stroke);
    painter.line_segment([pos2(c.x + dx, c.y), pos2(c.x - dx, c.y + dy)], stroke);
}

/// Navigation tab with an accent underline; `count` > 0 adds a counter.
pub fn tab(ui: &mut Ui, label: &str, count: usize, selected: bool) -> Response {
    let p = Palette::of(ui);
    let nav_h = crate::theme::metrics(ui).nav_tab_height;
    let color = if selected { p.text } else { p.text_dim };
    let font = crate::ui::fonts::semibold(TextSize::MD);
    let text = if count > 0 { format!("{label}  {count}") } else { label.to_owned() };
    let galley = ui.painter().layout_no_wrap(text, font, color);
    let (rect, response) =
        ui.allocate_exact_size(vec2(galley.size().x + 22.0, nav_h), Sense::click());
    if response.hovered() && !selected {
        ui.painter().rect_filled(rect.shrink2(vec2(1.0, 3.0)), Radius::MD, p.hover);
    }
    ui.painter().galley(rect.center() - galley.size() / 2.0, galley, color);
    if selected {
        let line = Rect::from_min_max(
            pos2(rect.left() + 8.0, rect.bottom() - 2.5),
            pos2(rect.right() - 8.0, rect.bottom()),
        );
        ui.painter().rect_filled(line, 1.5, p.accent);
    }
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::Button, true, selected, label)
    });
    response.on_hover_cursor(CursorIcon::PointingHand)
}

/// Closable diff tab styled as a tab card; preview tabs are rendered in italics.
/// Returns `(tab_response, close_clicked)`.
pub fn diff_tab(ui: &mut Ui, label: &str, selected: bool, preview: bool) -> (Response, bool) {
    let p = Palette::of(ui);
    let color = if selected { p.text } else { p.text_dim };
    let mut job = egui::text::LayoutJob::default();
    job.append(
        label,
        0.0,
        egui::TextFormat {
            font_id: if preview {
                FontId::proportional(TextSize::SM)
            } else {
                crate::ui::fonts::semibold(TextSize::SM)
            },
            color,
            italics: preview,
            ..Default::default()
        },
    );
    let galley = ui.painter().layout_job(job);
    let close_w = 16.0;
    let pad_left = 10.0;
    let pad_right = 6.0;
    let total_w = pad_left + galley.size().x + 6.0 + close_w + pad_right;
    let nav_h = crate::theme::metrics(ui).nav_tab_height;
    let (rect, response) = ui.allocate_exact_size(vec2(total_w, nav_h), Sense::click());
    let card = Rect::from_min_max(
        pos2(rect.left() + 1.0, rect.top() + 3.0),
        pos2(rect.right() - 1.0, rect.bottom()),
    );
    let tab_radius = egui::CornerRadius { nw: 6, ne: 6, sw: 0, se: 0 };

    let close_rect = Rect::from_center_size(
        pos2(card.right() - pad_right - close_w * 0.5, card.center().y),
        vec2(16.0, 16.0),
    );
    let close_resp = ui.interact(close_rect, response.id.with("close"), Sense::click()).pointer();
    let tab_hovered = response.hovered() || close_resp.hovered();

    let bg = if selected {
        p.bg
    } else if tab_hovered {
        p.hover
    } else {
        p.panel_bg
    };
    ui.painter().rect_filled(card, tab_radius, bg);
    let border_col = if selected { p.border } else { p.border.gamma_multiply(0.55) };
    ui.painter().rect_stroke(
        card,
        tab_radius,
        Stroke::new(1.0, border_col),
        egui::StrokeKind::Inside,
    );

    if selected {
        // Accent bar along the top of the active diff tab and blend bottom into content.
        let top_bar = Rect::from_min_max(
            pos2(card.left() + 1.0, card.top()),
            pos2(card.right() - 1.0, card.top() + 2.0),
        );
        ui.painter().rect_filled(top_bar, 1.0, p.accent);
        ui.painter().line_segment(
            [pos2(card.left() + 1.0, card.bottom()), pos2(card.right() - 1.0, card.bottom())],
            Stroke::new(1.5, p.bg),
        );
    }

    ui.painter().galley(
        pos2(card.left() + pad_left, card.center().y - galley.size().y / 2.0),
        galley,
        color,
    );

    if close_resp.hovered() {
        ui.painter().rect_filled(close_rect, Radius::SM, p.border);
    }
    let x_color = if close_resp.hovered() {
        p.text
    } else if selected || tab_hovered {
        p.text_dim
    } else {
        p.text_dim.gamma_multiply(0.65)
    };
    let c = close_rect.center();
    let r = 3.2;
    ui.painter().line_segment([pos2(c.x - r, c.y - r), pos2(c.x + r, c.y + r)], Stroke::new(1.3, x_color));
    ui.painter().line_segment([pos2(c.x + r, c.y - r), pos2(c.x - r, c.y + r)], Stroke::new(1.3, x_color));

    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::Button, true, selected, label)
    });
    let close_clicked = close_resp.clicked();
    let response = response.on_hover_cursor(CursorIcon::PointingHand);
    (response, close_clicked)
}

/// Small tinted label starting at `left`; returns the width used including a gap.
pub fn pill(painter: &Painter, left: f32, center_y: f32, text: &str, color: Color32) -> f32 {
    let galley = painter.layout_no_wrap(text.to_owned(), crate::ui::fonts::semibold(TextSize::XS), color);
    let width = galley.size().x + 12.0;
    let rect = Rect::from_min_size(pos2(left, center_y - 8.0), vec2(width, 16.0));
    painter.rect_filled(rect, 8.0, color.gamma_multiply(0.15));
    painter.galley(rect.center() - galley.size() / 2.0, galley, color);
    width + 5.0
}

/// A clickable list row of the given height with selection / hover background.
pub fn list_row(ui: &mut Ui, height: f32, selected: bool) -> (Rect, Response) {
    let p = Palette::of(ui);
    let (rect, response) =
        ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::click());
    let card = rect.shrink2(vec2(0.0, 1.0));
    if selected {
        ui.painter().rect_filled(card, Radius::MD, p.selected);
    } else if ui.rect_contains_pointer(rect) {
        ui.painter().rect_filled(card, Radius::MD, p.hover);
    }
    (rect, response)
}

/// Right-aligned widgets inside a painted row.
pub fn row_actions<R>(
    ui: &mut Ui,
    rect: Rect,
    id: impl std::hash::Hash + std::fmt::Debug,
    add: impl FnOnce(&mut Ui) -> R,
) -> R {
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .id_salt(id)
            .max_rect(rect.shrink2(vec2(8.0, 0.0)))
            .layout(egui::Layout::right_to_left(egui::Align::Center)),
    );
    add(&mut child)
}

/// Title bar of a management page: title, dimmed note and right-aligned controls.
pub fn page_header(ui: &mut Ui, title: &str, loading: bool, add: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(title).font(crate::ui::fonts::semibold(TextSize::LG)));
        if loading {
            ui.add(egui::Spinner::new().size(14.0));
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), add);
    });
    ui.add_space(Space::XS);
}

/// One selectable entry in [`searchable_picker`].
pub struct PickerItem<'a> {
    /// Stored value when selected (`None` represents an unset / "All…" option).
    pub value: Option<&'a str>,
    /// Display label in the dropdown list (also matched by the search query).
    pub label: Cow<'a, str>,
}

/// Fixed-width button that opens a picker, with the chevron at its right edge.
pub fn picker_button(ui: &mut Ui, text: LayoutJob, width: f32) -> Response {
    let response = ui.add(egui::Button::new(text).min_size(vec2(width, 26.0)));
    let center = pos2(response.rect.right() - 12.0, response.rect.center().y);
    let rect = Rect::from_center_size(center, vec2(10.0, 10.0));
    paint_icon(ui.painter(), rect, Icon::ChevronDown, Palette::of(ui).text_dim);
    response
}

/// Searchable dropdown picker with a filter input, Enter-to-select-first, and
/// virtualized scrolling. Transient filter text is stored in egui temp memory.
/// Returns `true` if `selected` changed.
pub fn searchable_picker(
    ui: &mut Ui,
    salt: &str,
    width: f32,
    selected: &mut Option<String>,
    placeholder: &str,
    hint: &str,
    items: &[PickerItem<'_>],
) -> bool {
    let p = Palette::of(ui);
    let mut changed = false;
    let current = selected.as_deref().filter(|s| !s.is_empty());
    let display = current.unwrap_or(placeholder);
    let text = elided((width - 34.0).max(40.0), &[(display, FontId::proportional(TextSize::MD), p.text)]);
    let btn = picker_button(ui, text, width).on_hover_text(display);
    let just_opened = btn.clicked();
    let query_id = egui::Id::unique((salt, "picker-query"));
    if just_opened {
        ui.ctx().data_mut(|d| d.insert_temp(query_id, String::new()));
    }

    egui::Popup::menu(&btn)
        .id(egui::Id::unique(salt))
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| {
            ui.set_width(width.max(320.0));
            let mut query = ui.ctx().data_mut(|d| d.get_temp::<String>(query_id).unwrap_or_default());
            let edit = FilterInput::new(&mut query)
                .hint_text(hint)
                .desired_width(f32::INFINITY)
                .margin(egui::Margin::symmetric(8, 5))
                .active_border()
                .show(ui);
            if just_opened {
                edit.request_focus();
            }

            let needle = query.trim().to_lowercase();
            let matches: Vec<&PickerItem<'_>> = items
                .iter()
                .filter(|item| needle.is_empty() || item.label.to_lowercase().contains(&needle))
                .collect();

            let enter = edit.has_focus()
                && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter));
            if enter && let Some(first) = matches.first() {
                *selected = first.value.map(str::to_owned);
                changed = true;
                ui.close();
            }

            ui.ctx().data_mut(|d| d.insert_temp(query_id, query));

            ui.add_space(Space::XS);
            egui::ScrollArea::vertical()
                .id_salt((salt, "scroll"))
                .max_height(320.0)
                .auto_shrink([false, false])
                .show_rows(ui, 24.0, matches.len(), |ui, range| {
                    for item in &matches[range] {
                        let is_selected = selected.as_deref() == item.value;
                        if ui.selectable_label(is_selected, item.label.as_ref()).clicked() {
                            *selected = item.value.map(str::to_owned);
                            changed = true;
                            ui.close();
                        }
                    }
                });
            if matches.is_empty() {
                ui.weak("No matching branches");
            }
        });
    changed
}

/// Convenience wrapper around [`searchable_picker`] for non-optional `String` values.
pub fn searchable_ref_picker(
    ui: &mut Ui,
    salt: &str,
    width: f32,
    value: &mut String,
    placeholder: &str,
    hint: &str,
    items: &[PickerItem<'_>],
) -> bool {
    let mut opt = (!value.is_empty()).then(|| value.clone());
    if searchable_picker(ui, salt, width, &mut opt, placeholder, hint, items) {
        *value = opt.unwrap_or_default();
        true
    } else {
        false
    }
}

/// Draw a strong orange border on a filter text input when `active` is true.
pub fn active_filter_border(ui: &Ui, response: &Response, active: bool) {
    if active {
        ui.painter().rect_stroke(
            response.rect,
            Radius::MD,
            Stroke::new(2.0, FILTER_ACTIVE),
            StrokeKind::Inside,
        );
    }
}

/// Right margin reserved inside a [`FilterInput`] for the inline clear (`×`) icon when non-empty.
const INLINE_CLEAR_RESERVE: i8 = 24;

/// Single-line filter/search text input with an inline clear (`×`) icon at the right edge
/// whenever the text is non-empty.
pub struct FilterInput<'a> {
    text: &'a mut String,
    id: Option<egui::Id>,
    hint: Option<egui::WidgetText>,
    desired_width: Option<f32>,
    margin: Option<egui::Margin>,
    frame: Option<egui::Frame>,
    clip_text: Option<bool>,
    active_border: bool,
}

/// Result returned by [`FilterInput::show`].
pub struct FilterInputResponse {
    /// The underlying `TextEdit` response.
    pub response: Response,
    /// `true` if the inline clear button was clicked this frame.
    pub cleared: bool,
}

impl FilterInputResponse {
    /// `true` if the text changed either by typing or by clicking the inline clear button.
    pub fn changed(&self) -> bool {
        self.response.changed() || self.cleared
    }
}

impl std::ops::Deref for FilterInputResponse {
    type Target = Response;
    fn deref(&self) -> &Self::Target {
        &self.response
    }
}

impl<'a> FilterInput<'a> {
    pub fn new(text: &'a mut String) -> Self {
        Self {
            text,
            id: None,
            hint: None,
            desired_width: None,
            margin: None,
            frame: None,
            clip_text: None,
            active_border: false,
        }
    }

    pub fn id(mut self, id: egui::Id) -> Self {
        self.id = Some(id);
        self
    }

    pub fn hint_text(mut self, hint: impl Into<egui::WidgetText>) -> Self {
        self.hint = Some(hint.into());
        self
    }

    pub fn desired_width(mut self, width: f32) -> Self {
        self.desired_width = Some(width);
        self
    }

    pub fn margin(mut self, margin: egui::Margin) -> Self {
        self.margin = Some(margin);
        self
    }

    pub fn frame(mut self, frame: egui::Frame) -> Self {
        self.frame = Some(frame);
        self
    }

    pub fn clip_text(mut self, clip: bool) -> Self {
        self.clip_text = Some(clip);
        self
    }

    /// Draw the orange active-filter border whenever `text.trim()` is non-empty.
    pub fn active_border(mut self) -> Self {
        self.active_border = true;
        self
    }

    pub fn show(self, ui: &mut Ui) -> FilterInputResponse {
        let has_text_before = !self.text.is_empty();
        // Default margin matches egui's TextEdit default (4, 2) so existing heights do not shift.
        let base_margin = self.margin.unwrap_or(egui::Margin::symmetric(4, 2));
        let margin = if has_text_before {
            egui::Margin {
                right: base_margin.right.max(INLINE_CLEAR_RESERVE),
                ..base_margin
            }
        } else {
            base_margin
        };

        let mut edit = egui::TextEdit::singleline(self.text).margin(margin);
        if let Some(id) = self.id {
            edit = edit.id(id);
        }
        if let Some(hint) = self.hint {
            edit = edit.hint_text(hint);
        }
        if let Some(w) = self.desired_width {
            edit = edit.desired_width(w);
        }
        if let Some(frame) = self.frame {
            edit = edit.frame(frame);
        }
        if let Some(clip) = self.clip_text {
            edit = edit.clip_text(clip);
        }

        let response = ui.add(edit);

        let mut cleared = false;
        if !self.text.is_empty() {
            let btn_size = (response.rect.height() - 6.0).clamp(14.0, 18.0);
            let center = pos2(
                response.rect.right() - 4.0 - btn_size * 0.5,
                response.rect.center().y,
            );
            let clear_rect = Rect::from_center_size(center, vec2(btn_size, btn_size));
            let clear_id = response.id.with("inline-clear");
            let clear_resp = ui.interact(clear_rect, clear_id, Sense::click());
            let p = Palette::of(ui);
            let enabled = ui.is_enabled();
            if enabled && clear_resp.hovered() {
                ui.painter().rect_filled(clear_rect, Radius::SM, p.hover);
            }
            let icon_color = if !enabled {
                p.text_dim.gamma_multiply(0.5)
            } else if clear_resp.hovered() {
                p.text
            } else {
                p.text_dim
            };
            paint_icon(ui.painter(), clear_rect, Icon::Close, icon_color);
            clear_resp.widget_info(|| {
                egui::WidgetInfo::labeled(egui::Role::Button, enabled, "Clear filter")
            });
            let clear_resp = clear_resp.pointer().on_hover_text("Clear filter");
            if clear_resp.clicked() {
                self.text.clear();
                cleared = true;
                response.request_focus();
                ui.ctx().request_repaint();
            }
        }

        if self.active_border {
            active_filter_border(ui, &response, !self.text.trim().is_empty());
        }

        FilterInputResponse { response, cleared }
    }
}
