//! Design tokens, palette and egui style. Read colors through `Palette::of(ui)`.
use egui::Color32;

/// Type scale. Every font size in the UI is one of these.
pub struct TextSize;
impl TextSize {
    pub const XS: f32 = 11.0;
    pub const SM: f32 = 12.0;
    pub const MD: f32 = 13.0;
    pub const LG: f32 = 15.0;
    pub const XL: f32 = 20.0;
}

/// Spacing scale.
pub struct Space;
impl Space {
    pub const XS: f32 = 4.0;
    pub const SM: f32 = 8.0;
    pub const MD: f32 = 12.0;
    pub const LG: f32 = 16.0;
    pub const XL: f32 = 24.0;
}

/// Corner radius scale: small marks, controls and rows, cards and windows.
pub struct Radius;
impl Radius {
    pub const SM: f32 = 4.0;
    pub const MD: f32 = 6.0;
    pub const LG: f32 = 10.0;
}

#[derive(Clone, Copy)]
pub struct Palette {
    /// Surface 1: content.
    pub bg: Color32,
    /// Surface 2: sidebars, toolbars, bars.
    pub panel_bg: Color32,
    /// Surface 3: windows, menus, toasts.
    pub raised: Color32,
    /// Fill of a secondary button.
    pub control: Color32,
    pub hover: Color32,
    pub selected: Color32,
    pub border: Color32,
    pub text: Color32,
    pub text_dim: Color32,
    /// Accent for text, icons and lines.
    pub accent: Color32,
    /// Accent for filled areas; readable under `accent_text`.
    pub accent_fill: Color32,
    pub accent_text: Color32,
    /// Filled destructive / confirming buttons, under `accent_text`.
    pub danger_fill: Color32,
    pub success_fill: Color32,
    pub modified: Color32,
    pub added: Color32,
    pub deleted: Color32,
    pub conflict: Color32,
}

const fn rgb(v: u32) -> Color32 {
    Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

pub const LIGHT: Palette = Palette {
    bg: rgb(0xffffff),
    panel_bg: rgb(0xf7f8fa),
    raised: rgb(0xffffff),
    control: rgb(0xf0f2f5),
    hover: rgb(0xe8ebf0),
    selected: rgb(0xdfe8fb),
    border: rgb(0xe4e6eb),
    text: rgb(0x1f2328),
    text_dim: rgb(0x6e7581),
    accent: rgb(0x2563eb),
    accent_fill: rgb(0x2563eb),
    danger_fill: rgb(0xcf222e),
    success_fill: rgb(0x1a7f37),
    accent_text: rgb(0xffffff),
    modified: rgb(0xa86b00),
    added: rgb(0x1a7f37),
    deleted: rgb(0xcf222e),
    conflict: rgb(0x8250df),
};

pub const DARK: Palette = Palette {
    bg: rgb(0x16181d),
    panel_bg: rgb(0x1c1f25),
    raised: rgb(0x22262e),
    control: rgb(0x262a33),
    hover: rgb(0x2e333d),
    selected: rgb(0x23375e),
    border: rgb(0x2c303a),
    text: rgb(0xe4e6eb),
    text_dim: rgb(0x8b929e),
    accent: rgb(0x4c8dff),
    accent_fill: rgb(0x2f6fe0),
    danger_fill: rgb(0xc93c37),
    success_fill: rgb(0x238636),
    accent_text: rgb(0xffffff),
    modified: rgb(0xe2b341),
    added: rgb(0x4ac26b),
    deleted: rgb(0xf47067),
    conflict: rgb(0xb083f0),
};

/// Lane colors for the commit graph.
pub const LANES: [Color32; 10] = [
    rgb(0x0085d9),
    rgb(0xd9008f),
    rgb(0x00b32d),
    rgb(0xd98500),
    rgb(0x8e00d9),
    rgb(0x00b8b0),
    rgb(0xe0343a),
    rgb(0x78b800),
    rgb(0xc9552c),
    rgb(0x5d3bd9),
];

/// Strong orange border color for active filter inputs.
pub const FILTER_ACTIVE: Color32 = Color32::from_rgb(249, 115, 22);

impl Palette {
    pub fn of(ui: &egui::Ui) -> Palette {
        if ui.visuals().dark_mode { DARK } else { LIGHT }
    }
}

/// Apply spacing, typography and widget visuals to both the light and dark egui styles.
pub fn setup(ctx: &egui::Context) {
    use egui::{CornerRadius, FontFamily, FontId, Margin, Stroke, TextStyle, Theme, vec2};

    for (theme, p) in [(Theme::Light, LIGHT), (Theme::Dark, DARK)] {
        ctx.style_mut_of(theme, |s| {
            s.text_styles = [
                (TextStyle::Heading, FontId::new(TextSize::LG, FontFamily::Proportional)),
                (TextStyle::Body, FontId::new(TextSize::MD, FontFamily::Proportional)),
                (TextStyle::Button, FontId::new(TextSize::MD, FontFamily::Proportional)),
                (TextStyle::Small, FontId::new(TextSize::SM, FontFamily::Proportional)),
                (TextStyle::Monospace, FontId::new(TextSize::SM, FontFamily::Monospace)),
            ]
            .into();

            s.spacing.item_spacing = vec2(Space::SM, Space::XS);
            s.spacing.button_padding = vec2(Space::SM, Space::XS);
            s.spacing.interact_size.y = 26.0;
            s.spacing.menu_margin = Margin::same(Space::SM as i8);
            s.spacing.window_margin = Margin::same(Space::LG as i8);
            s.interaction.selectable_labels = false;

            let v = &mut s.visuals;
            // egui applies this to buttons only; other clickables use `widgets::Pointer`.
            v.interact_cursor = Some(egui::CursorIcon::PointingHand);
            v.panel_fill = p.panel_bg;
            v.window_fill = p.raised;
            v.window_stroke = Stroke::new(1.0, p.border);
            v.window_corner_radius = CornerRadius::same(Radius::LG as u8);
            v.menu_corner_radius = CornerRadius::same(Radius::LG as u8);
            v.extreme_bg_color = p.bg;
            v.faint_bg_color = p.panel_bg;
            v.hyperlink_color = p.accent;
            v.warn_fg_color = p.modified;
            v.error_fg_color = p.deleted;
            v.selection.bg_fill = p.selected;
            v.selection.stroke = Stroke::new(1.0, p.accent);

            let radius = CornerRadius::same(Radius::MD as u8);
            let w = &mut v.widgets;
            w.noninteractive.bg_fill = p.panel_bg;
            w.noninteractive.bg_stroke = Stroke::new(1.0, p.border);
            w.noninteractive.fg_stroke = Stroke::new(1.0, p.text);
            w.noninteractive.corner_radius = radius;
            for (state, fill) in [
                (&mut w.inactive, p.control),
                (&mut w.hovered, p.hover),
                (&mut w.active, p.selected),
                (&mut w.open, p.hover),
            ] {
                state.bg_fill = fill;
                state.weak_bg_fill = fill;
                state.bg_stroke = Stroke::new(1.0, p.border);
                state.fg_stroke = Stroke::new(1.0, p.text);
                state.corner_radius = radius;
                state.expansion = 0.0;
            }
            // Checkboxes and radio buttons sit on the content color, like text fields.
            w.inactive.bg_fill = p.bg;
            w.hovered.bg_stroke = Stroke::new(1.0, p.text_dim.gamma_multiply(0.5));
        });
    }
}

/// Adjust spacing and control density for both light and dark themes.
pub fn apply_density(ctx: &egui::Context, compact: bool) {
    use egui::{Theme, vec2};
    for theme in [Theme::Light, Theme::Dark] {
        ctx.style_mut_of(theme, |s| {
            if compact {
                s.spacing.item_spacing = vec2(Space::XS, Space::XS);
                s.spacing.button_padding = vec2(Space::SM, 2.0);
                s.spacing.interact_size.y = 22.0;
            } else {
                s.spacing.item_spacing = vec2(Space::SM, Space::XS);
                s.spacing.button_padding = vec2(Space::SM, Space::XS);
                s.spacing.interact_size.y = 26.0;
            }
        });
    }
}

/// Frame with comfortable inner padding for `egui::Modal` dialogs.
pub fn modal_frame(ctx: &egui::Context) -> egui::Frame {
    let mut frame = egui::Frame::window(&ctx.global_style());
    frame.inner_margin = egui::Margin::same(Space::XL as i8);
    frame
}
