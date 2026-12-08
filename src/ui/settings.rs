//! Settings modal: Theme (System/Dark/Light), Diff layout (Inline/Side-by-Side),
//! and customizable keyboard shortcuts persisted in SQLite (`settings.db`).
use crate::app::App;
use crate::settings_db::{ShortcutAction, ThemeMode, capture_key_press};
use crate::ui::fonts::semibold;
use crate::ui::widgets;
use egui::{Align2, Color32, FontId, Id, Key, RichText, vec2};

#[derive(Default)]
pub struct SettingsModal {
    pub recording: Option<ShortcutAction>,
}

impl App {
    pub(crate) fn open_settings(&mut self) {
        self.settings_modal = Some(SettingsModal::default());
    }

    pub(crate) fn settings_ui(&mut self, ctx: &egui::Context) {
        let Some(mut modal) = self.settings_modal.take() else {
            return;
        };
        let p = if ctx.global_style().visuals.dark_mode {
            crate::theme::DARK
        } else {
            crate::theme::LIGHT
        };
        let mut open = true;
        let mut close = false;

        if let Some(action) = modal.recording {
            if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape)) {
                modal.recording = None;
            } else if let Some(binding) = capture_key_press(ctx) {
                self.settings.set_shortcut(action, binding);
                modal.recording = None;
            }
        } else if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape)) {
            close = true;
        }

        let rect = ctx.content_rect();
        egui::Area::new(Id::unique("settings-backdrop"))
            .order(egui::Order::Middle)
            .fixed_pos(rect.min)
            .show(ctx, |ui| {
                let r = ui.allocate_response(rect.size(), egui::Sense::click());
                ui.painter().rect_filled(rect, 0.0, Color32::from_black_alpha(120));
                if r.clicked() && modal.recording.is_none() {
                    close = true;
                }
            });

        egui::Window::new("Settings")
            .id(Id::unique("settings-window"))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0))
            .fixed_size(vec2(560.0, 500.0))
            .show(ctx, |ui| {
                // Appearance section.
                ui.label(RichText::new("APPEARANCE").font(semibold(11.5)).color(p.text_dim));
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.label("Theme");
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        for mode in ThemeMode::ALL.into_iter().rev() {
                            let active = self.settings.theme_mode == mode;
                            let btn = egui::Button::new(mode.label())
                                .fill(if active { p.selected } else { p.panel_bg });
                            if ui.add(btn).clicked() {
                                self.settings.set_theme_mode(mode);
                                self.apply_theme(ctx);
                            }
                        }
                    });
                });

                ui.add_space(10.0);
                ui.separator();
                ui.add_space(8.0);

                // Diff view section.
                ui.label(RichText::new("DIFF VIEW").font(semibold(11.5)).color(p.text_dim));
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.label("Default diff layout");
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        for (label, split) in [("Side-by-Side", true), ("Inline (Unified)", false)] {
                            let active = self.settings.diff_side_by_side == split;
                            let btn = egui::Button::new(label)
                                .fill(if active { p.selected } else { p.panel_bg });
                            if ui.add(btn).clicked() {
                                self.settings.set_diff_side_by_side(split);
                                ctx.data_mut(|d| {
                                    d.insert_temp(Id::unique("diff-split"), split);
                                });
                            }
                        }
                    });
                });

                ui.add_space(10.0);
                ui.separator();
                ui.add_space(8.0);

                // Keyboard shortcuts section.
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("KEYBOARD SHORTCUTS")
                            .font(semibold(11.5))
                            .color(p.text_dim),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let any_custom = !self.settings.custom_shortcuts.is_empty();
                        if ui
                            .add_enabled(any_custom, egui::Button::new("Reset all"))
                            .clicked()
                        {
                            self.settings.reset_all_shortcuts();
                            modal.recording = None;
                        }
                    });
                });
                ui.add_space(4.0);

                let list_h = (ui.available_height() - 42.0).max(160.0);
                egui::ScrollArea::vertical()
                    .id_salt("settings-shortcuts")
                    .max_height(list_h)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        for action in ShortcutAction::ALL {
                            let is_rec = modal.recording == Some(action);
                            let custom = self.settings.is_customized(action);
                            let binding = self.settings.binding(action);
                            ui.horizontal(|ui| {
                                ui.set_height(28.0);
                                ui.label(action.label());
                                if custom {
                                    ui.label(
                                        RichText::new("modified")
                                            .font(FontId::proportional(10.5))
                                            .color(p.accent),
                                    );
                                }
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if ui
                                            .add_enabled(custom, egui::Button::new("Reset"))
                                            .clicked()
                                        {
                                            self.settings.reset_shortcut(action);
                                            if is_rec {
                                                modal.recording = None;
                                            }
                                        }
                                        let label = if is_rec {
                                            "Press shortcut…".to_string()
                                        } else {
                                            binding.format()
                                        };
                                        let btn = egui::Button::new(
                                            RichText::new(label).monospace().color(if is_rec {
                                                p.accent
                                            } else {
                                                p.text
                                            }),
                                        )
                                        .min_size(vec2(128.0, 22.0));
                                        if ui
                                            .add(btn)
                                            .on_hover_text("Click and press a new key combination")
                                            .clicked()
                                        {
                                            modal.recording =
                                                if is_rec { None } else { Some(action) };
                                        }
                                    },
                                );
                            });
                            ui.separator();
                        }
                    });

                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("Saved to SQLite (settings.db)")
                            .font(FontId::proportional(11.0))
                            .color(p.text_dim),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if widgets::primary_button(ui, "Done", 76.0).clicked() {
                            close = true;
                        }
                    });
                });
            });

        if open && !close {
            self.settings_modal = Some(modal);
        }
    }
}
