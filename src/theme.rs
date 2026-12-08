//! Palette and egui style. Read colors through `Palette::of(ui)`.
use egui::Color32;

#[derive(Clone, Copy)]
pub struct Palette {
    pub bg: Color32,
    pub sidebar_bg: Color32,
    pub panel_bg: Color32,
    pub hover: Color32,
    pub selected: Color32,
    pub border: Color32,
    pub text: Color32,
    pub text_dim: Color32,
    pub accent: Color32,
    pub accent_text: Color32,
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
    sidebar_bg: rgb(0xf7f8fa),
    panel_bg: rgb(0xfbfbfc),
    hover: rgb(0xeceef2),
    selected: rgb(0xdfe8fb),
    border: rgb(0xe4e6eb),
    text: rgb(0x1f2328),
    text_dim: rgb(0x6e7581),
    accent: rgb(0x2563eb),
    accent_text: rgb(0xffffff),
    modified: rgb(0xa86b00),
    added: rgb(0x1a7f37),
    deleted: rgb(0xcf222e),
    conflict: rgb(0x8250df),
};

pub const DARK: Palette = Palette {
    bg: rgb(0x16181d),
    sidebar_bg: rgb(0x1b1e24),
    panel_bg: rgb(0x1f2229),
    hover: rgb(0x272b34),
    selected: rgb(0x23375e),
    border: rgb(0x2c303a),
    text: rgb(0xe4e6eb),
    text_dim: rgb(0x8b929e),
    accent: rgb(0x4c8dff),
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
                (TextStyle::Heading, FontId::new(17.0, FontFamily::Proportional)),
                (TextStyle::Body, FontId::new(13.5, FontFamily::Proportional)),
                (TextStyle::Button, FontId::new(13.0, FontFamily::Proportional)),
                (TextStyle::Small, FontId::new(11.5, FontFamily::Proportional)),
                (TextStyle::Monospace, FontId::new(12.5, FontFamily::Monospace)),
            ]
            .into();

            s.spacing.item_spacing = vec2(6.0, 5.0);
            s.spacing.button_padding = vec2(9.0, 4.0);
            s.spacing.interact_size.y = 26.0;
            s.spacing.menu_margin = Margin::same(6);
            s.spacing.window_margin = Margin::same(16);
            s.interaction.selectable_labels = false;

            let v = &mut s.visuals;
            v.panel_fill = p.panel_bg;
            v.window_fill = p.bg;
            v.window_stroke = Stroke::new(1.0, p.border);
            v.window_corner_radius = CornerRadius::same(10);
            v.menu_corner_radius = CornerRadius::same(8);
            v.extreme_bg_color = p.bg;
            v.faint_bg_color = p.sidebar_bg;
            v.hyperlink_color = p.accent;
            v.warn_fg_color = p.modified;
            v.error_fg_color = p.deleted;
            v.selection.bg_fill = p.selected;
            v.selection.stroke = Stroke::new(1.0, p.accent);

            let radius = CornerRadius::same(6);
            let w = &mut v.widgets;
            w.noninteractive.bg_fill = p.panel_bg;
            w.noninteractive.bg_stroke = Stroke::new(1.0, p.border);
            w.noninteractive.fg_stroke = Stroke::new(1.0, p.text);
            w.noninteractive.corner_radius = radius;
            for (state, fill) in [
                (&mut w.inactive, p.bg),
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
                s.spacing.item_spacing = vec2(5.0, 3.0);
                s.spacing.button_padding = vec2(7.0, 2.5);
                s.spacing.interact_size.y = 22.0;
            } else {
                s.spacing.item_spacing = vec2(6.0, 5.0);
                s.spacing.button_padding = vec2(9.0, 4.0);
                s.spacing.interact_size.y = 26.0;
            }
        });
    }
}

/// Frame with comfortable inner padding for `egui::Modal` dialogs.
pub fn modal_frame(ctx: &egui::Context) -> egui::Frame {
    let mut frame = egui::Frame::window(&ctx.global_style());
    frame.inner_margin = egui::Margin::same(20);
    frame
}
