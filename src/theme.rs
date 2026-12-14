//! Design tokens, palette, density metrics and egui style. Read colors through `Palette::of(ui)`.
use crate::settings_db::Density;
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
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
    pub statusbar_bg: Color32,
    pub statusbar_text: Color32,
    pub tab_active_bg: Color32,
    pub diff_added_bg: Color32,
    pub diff_removed_bg: Color32,
}

const fn rgb(v: u32) -> Color32 {
    Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

pub const LIGHT: Palette = Palette {
    bg: rgb(0xffffff),
    panel_bg: rgb(0xf6f8fa),
    raised: rgb(0xffffff),
    control: rgb(0xeff2f6),
    hover: rgb(0xe6eaf0),
    selected: rgb(0xdce8fc),
    border: rgb(0xe1e5ec),
    text: rgb(0x1b1f24),
    text_dim: rgb(0x656d78),
    accent: rgb(0x2563eb),
    accent_fill: rgb(0x2563eb),
    danger_fill: rgb(0xcf222e),
    success_fill: rgb(0x1a7f37),
    accent_text: rgb(0xffffff),
    modified: rgb(0xa86b00),
    added: rgb(0x1a7f37),
    deleted: rgb(0xcf222e),
    conflict: rgb(0x8250df),
    statusbar_bg: rgb(0xf6f8fa),
    statusbar_text: rgb(0x656d78),
    tab_active_bg: rgb(0xffffff),
    diff_added_bg: rgb(0xe1eee5),
    diff_removed_bg: rgb(0xf9e2e4),
};

pub const DARK: Palette = Palette {
    bg: rgb(0x111317),
    panel_bg: rgb(0x171a20),
    raised: rgb(0x1e222a),
    control: rgb(0x242933),
    hover: rgb(0x2b313d),
    selected: rgb(0x1f365c),
    border: rgb(0x282d38),
    text: rgb(0xe8ebf0),
    text_dim: rgb(0x8c95a6),
    accent: rgb(0x5899ff),
    accent_fill: rgb(0x2f6feb),
    danger_fill: rgb(0xd13834),
    success_fill: rgb(0x269240),
    accent_text: rgb(0xffffff),
    modified: rgb(0xe5b546),
    added: rgb(0x4cc36f),
    deleted: rgb(0xf47067),
    conflict: rgb(0xb388ff),
    statusbar_bg: rgb(0x171a20),
    statusbar_text: rgb(0x8c95a6),
    tab_active_bg: rgb(0x111317),
    diff_added_bg: rgb(0x192a22),
    diff_removed_bg: rgb(0x2f1f21),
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

#[derive(Clone)]
struct ActivePalettes {
    light: Palette,
    dark: Palette,
    revision: u64,
}

fn active_palettes_id() -> egui::Id {
    egui::Id::unique("nightgit_active_palettes")
}

impl Palette {
    pub fn of(ui: &egui::Ui) -> Palette {
        let dark = ui.visuals().dark_mode;
        ui.ctx().data(|d| {
            d.get_temp::<ActivePalettes>(active_palettes_id())
                .map(|ap| if dark { ap.dark } else { ap.light })
                .unwrap_or(if dark { DARK } else { LIGHT })
        })
    }

    pub fn for_ctx(ctx: &egui::Context) -> Palette {
        let dark = ctx.global_style().visuals.dark_mode;
        ctx.data(|d| {
            d.get_temp::<ActivePalettes>(active_palettes_id())
                .map(|ap| if dark { ap.dark } else { ap.light })
                .unwrap_or(if dark { DARK } else { LIGHT })
        })
    }
}

pub fn theme_revision(ctx: &egui::Context) -> u64 {
    ctx.data(|d| {
        d.get_temp::<ActivePalettes>(active_palettes_id())
            .map(|ap| ap.revision)
            .unwrap_or(0)
    })
}

fn apply_visuals(v: &mut egui::Visuals, is_dark: bool, p: Palette) {
    use egui::{CornerRadius, Stroke};

    // egui applies this to buttons only; other clickables use `widgets::Pointer`.
    v.interact_cursor = Some(egui::CursorIcon::PointingHand);
    v.panel_fill = p.panel_bg;
    v.window_fill = p.raised;
    v.window_stroke = Stroke::new(1.0, p.border);
    v.window_corner_radius = CornerRadius::same(Radius::LG as u8);
    v.menu_corner_radius = CornerRadius::same(Radius::LG as u8);
    let shadow_alpha = if is_dark { 110 } else { 28 };
    v.window_shadow = egui::Shadow {
        offset: [0, 8],
        blur: 24,
        spread: 0,
        color: Color32::from_black_alpha(shadow_alpha),
    };
    v.popup_shadow = egui::Shadow {
        offset: [0, 4],
        blur: 14,
        spread: 0,
        color: Color32::from_black_alpha(shadow_alpha),
    };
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
    w.hovered.bg_stroke = Stroke::new(1.0, p.accent.gamma_multiply(0.55));
    w.active.bg_stroke = Stroke::new(1.0, p.accent);
}

/// Apply light and dark palettes to egui visuals, store them in context data, and bump revision.
pub fn apply_palettes(ctx: &egui::Context, light: Palette, dark: Palette) {
    use egui::Theme;

    ctx.data_mut(|d| {
        let revision = d
            .get_temp::<ActivePalettes>(active_palettes_id())
            .map(|ap| ap.revision.saturating_add(1))
            .unwrap_or(1);
        d.insert_temp(
            active_palettes_id(),
            ActivePalettes { light, dark, revision },
        );
    });

    for (theme, p) in [(Theme::Light, light), (Theme::Dark, dark)] {
        ctx.style_mut_of(theme, |s| {
            apply_visuals(&mut s.visuals, theme == Theme::Dark, p);
        });
    }
}

/// Apply spacing, typography and widget visuals to both the light and dark egui styles.
pub fn setup(ctx: &egui::Context) {
    use egui::{FontFamily, FontId, Margin, TextStyle, Theme, vec2};

    for theme in [Theme::Light, Theme::Dark] {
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
            s.spacing.button_padding = vec2(10.0, 5.0);
            s.spacing.interact_size.y = 28.0;
            s.spacing.menu_margin = Margin::same(Space::SM as i8);
            s.spacing.window_margin = Margin::same(Space::LG as i8);
            s.spacing.scroll = egui::style::ScrollStyle {
                bar_width: 6.0,
                floating_width: 4.0,
                bar_inner_margin: 1.0,
                bar_outer_margin: 2.0,
                ..egui::style::ScrollStyle::floating()
            };
            s.interaction.selectable_labels = false;
        });
    }

    apply_palettes(ctx, LIGHT, DARK);
}

#[derive(Clone, Copy, Debug)]
pub struct DensityMetrics {
    pub item_spacing: egui::Vec2,
    pub button_padding: egui::Vec2,
    pub interact_y: f32,
    pub panel_margin: egui::Margin,
    pub toolbar_margin: egui::Margin,
    pub statusbar_margin: egui::Margin,
    pub tab_height: f32,
    pub nav_tab_height: f32,
    pub toolbar_height: f32,
    pub icon_btn_size: f32,
    pub activity_bar_w: f32,
    pub activity_item_size: f32,
    pub graph_row_h: f32,
    pub graph_header_h: f32,
    pub repo_row_h: f32,
    pub repo_group_h: f32,
    pub file_row_h: f32,
    pub commit_row_h: f32,
    pub list_row_h: f32,
}

impl DensityMetrics {
    pub const fn for_density(density: Density) -> Self {
        use egui::{Margin, vec2};
        match density {
            Density::Comfort => Self {
                item_spacing: vec2(8.0, 4.0),
                button_padding: vec2(10.0, 5.0),
                interact_y: 28.0,
                panel_margin: Margin::symmetric(10, 8),
                toolbar_margin: Margin::symmetric(12, 8),
                statusbar_margin: Margin::symmetric(10, 4),
                tab_height: 34.0,
                nav_tab_height: 32.0,
                toolbar_height: 30.0,
                icon_btn_size: 26.0,
                activity_bar_w: 44.0,
                activity_item_size: 34.0,
                graph_row_h: 28.0,
                graph_header_h: 28.0,
                repo_row_h: 46.0,
                repo_group_h: 28.0,
                file_row_h: 26.0,
                commit_row_h: 46.0,
                list_row_h: 28.0,
            },
            Density::Compact => Self {
                item_spacing: vec2(6.0, 3.0),
                button_padding: vec2(8.0, 3.0),
                interact_y: 23.0,
                panel_margin: Margin::symmetric(7, 5),
                toolbar_margin: Margin::symmetric(9, 5),
                statusbar_margin: Margin::symmetric(8, 2),
                tab_height: 28.0,
                nav_tab_height: 26.0,
                toolbar_height: 26.0,
                icon_btn_size: 22.0,
                activity_bar_w: 38.0,
                activity_item_size: 30.0,
                graph_row_h: 23.0,
                graph_header_h: 24.0,
                repo_row_h: 40.0,
                repo_group_h: 24.0,
                file_row_h: 22.0,
                commit_row_h: 38.0,
                list_row_h: 23.0,
            },
            Density::CompactCompact => Self {
                item_spacing: vec2(5.0, 2.0),
                button_padding: vec2(7.0, 2.0),
                interact_y: 20.0,
                panel_margin: Margin::symmetric(6, 4),
                toolbar_margin: Margin::symmetric(7, 4),
                statusbar_margin: Margin::symmetric(6, 2),
                tab_height: 25.0,
                nav_tab_height: 23.0,
                toolbar_height: 23.0,
                icon_btn_size: 20.0,
                activity_bar_w: 36.0,
                activity_item_size: 27.0,
                graph_row_h: 21.0,
                graph_header_h: 22.0,
                repo_row_h: 26.0,
                repo_group_h: 22.0,
                file_row_h: 20.0,
                commit_row_h: 36.0,
                list_row_h: 20.0,
            },
        }
    }
}

fn density_id() -> egui::Id {
    egui::Id::unique("nightgit-density")
}

pub fn density_of(ctx: &egui::Context) -> Density {
    ctx.data(|d| d.get_temp::<Density>(density_id()).unwrap_or_default())
}

pub fn metrics(ui: &egui::Ui) -> DensityMetrics {
    DensityMetrics::for_density(density_of(ui.ctx()))
}

/// Adjust spacing and control density for both light and dark themes.
pub fn apply_density(ctx: &egui::Context, density: Density) {
    use egui::Theme;
    ctx.data_mut(|d| d.insert_temp(density_id(), density));
    let m = DensityMetrics::for_density(density);
    for theme in [Theme::Light, Theme::Dark] {
        ctx.style_mut_of(theme, |s| {
            s.spacing.item_spacing = m.item_spacing;
            s.spacing.button_padding = m.button_padding;
            s.spacing.interact_size.y = m.interact_y;
        });
    }
}

/// Frame with comfortable inner padding for `egui::Modal` dialogs.
pub fn modal_frame(ctx: &egui::Context) -> egui::Frame {
    let mut frame = egui::Frame::window(&ctx.global_style());
    frame.inner_margin = egui::Margin::same(Space::XL as i8);
    frame
}
