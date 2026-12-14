//! Settings modal: Theme (System/Dark/Light), Diff layout (Inline/Side-by-Side),
//! and customizable keyboard shortcuts persisted in SQLite (`settings.db`).
use crate::ui::widgets::Pointer as _;
use crate::theme::{Radius, Space, TextSize};
use crate::app::App;
use crate::azure;
use crate::github;
use crate::settings_db::{CommitButtonMode, Density, ShortcutAction, ThemeMode, capture_key_press};
use crate::ui::fonts::semibold;
use crate::ui::widgets;
use egui::{Align2, Color32, FontId, Frame, Id, Key, Margin, RichText, Stroke, vec2};

#[derive(Default)]
pub struct KeybindingsModal {
    pub recording: Option<ShortcutAction>,
    pub filter: String,
}

#[derive(Default)]
pub struct SettingsModal {
    pub keybindings: Option<KeybindingsModal>,
    pub azure_host: String,
    pub azure_org: String,
    pub azure_pat: String,
    pub azure_custom_hosts: String,
    pub azure_msg: Option<(bool, String)>,
    pub github_host: String,
    pub github_token: String,
    pub github_custom_hosts: String,
    pub github_msg: Option<(bool, String)>,
}

impl App {
    pub(crate) fn open_settings(&mut self) {
        let (host, org) = self
            .view
            .azure_repo
            .as_ref()
            .map(|(_, a)| (a.host.clone(), a.org.clone()))
            .unwrap_or_else(|| ("dev.azure.com".into(), String::new()));
        let gh_host = self
            .view
            .github_repo
            .as_ref()
            .map(|(_, g)| g.host.clone())
            .unwrap_or_else(|| "github.com".into());
        self.settings_modal = Some(SettingsModal {
            keybindings: None,
            azure_host: host,
            azure_org: org,
            azure_pat: String::new(),
            azure_custom_hosts: self.settings.azure_custom_hosts.join(", "),
            azure_msg: None,
            github_host: gh_host,
            github_token: String::new(),
            github_custom_hosts: self.settings.github_custom_hosts.join(", "),
            github_msg: None,
        });
    }

    pub(crate) fn settings_ui(&mut self, ctx: &egui::Context) {
        let Some(mut modal) = self.settings_modal.take() else {
            return;
        };
        let p = crate::theme::Palette::for_ctx(ctx);

        if let Some(mut kb) = modal.keybindings.take() {
            let keep_kb = self.keybindings_ui(ctx, &p, &mut kb);
            if keep_kb {
                modal.keybindings = Some(kb);
            }
            self.settings_modal = Some(modal);
            return;
        }

        let mut open = true;
        let mut close = false;

        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape)) {
            close = true;
        }

        let rect = ctx.content_rect();
        egui::Area::new(Id::unique("settings-backdrop"))
            .order(egui::Order::Middle)
            .fixed_pos(rect.min)
            .show(ctx, |ui| {
                let r = ui.allocate_response(rect.size(), egui::Sense::click());
                ui.painter().rect_filled(rect, 0.0, Color32::from_black_alpha(120));
                if r.clicked() {
                    close = true;
                }
            });

        egui::Window::new("Settings")
            .id(Id::unique("settings-window"))
            .order(egui::Order::Foreground)
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0))
            .fixed_size(vec2(560.0, 540.0))
            .show(ctx, |ui| {
                egui::ScrollArea::vertical()
                    .max_height(460.0)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                // Appearance section.
                section_card(ui, &p, "APPEARANCE", |ui| {
                    ui.horizontal(|ui| {
                        ui.label("Theme");
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            for mode in ThemeMode::ALL.into_iter().rev() {
                                let active = self.settings.theme_mode == mode;
                                if segmented_button(ui, &p, mode.label(), active).clicked() {
                                    self.settings.set_theme_mode(mode);
                                    self.apply_theme(ctx);
                                }
                            }
                        });
                    });
                    ui.add_space(Space::XS);
                    ui.horizontal(|ui| {
                        ui.label("UI Scale");
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let mut scale = self.settings.ui_scale;
                            if (scale - 1.0).abs() > 0.001 && ui.small_button("Reset").clicked() {
                                scale = 1.0;
                            }
                            if ui.small_button("+").on_hover_text("Zoom in (Ctrl+=)").clicked() {
                                scale = (scale + 0.05).min(1.50);
                            }
                            let pct = (scale * 200.0).round() / 2.0;
                            let label = if pct.fract().abs() < 0.01 {
                                format!("{pct:.0}%")
                            } else {
                                format!("{pct:.1}%")
                            };
                            ui.label(
                                RichText::new(label)
                                    .monospace()
                                    .color(p.text),
                            );
                            if ui.small_button("−").on_hover_text("Zoom out (Ctrl+-)").clicked() {
                                scale = (scale - 0.05).max(0.80);
                            }
                            let slider = egui::Slider::new(&mut scale, 0.80..=1.50)
                                .step_by(0.005)
                                .show_value(false);
                            ui.add_sized(vec2(120.0, 18.0), slider);
                            if (scale - self.settings.ui_scale).abs() > 0.001 {
                                self.settings.set_ui_scale(scale);
                                self.apply_theme(ctx);
                            }
                        });
                    });
                    ui.add_space(Space::XS);
                    ui.horizontal(|ui| {
                        ui.label("Density");
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            for density in Density::ALL.into_iter().rev() {
                                let active = self.settings.density == density;
                                if segmented_button(ui, &p, density.label(), active).clicked() {
                                    self.settings.set_density(density);
                                    self.apply_theme(ctx);
                                }
                            }
                        });
                    });
                    ui.add_space(Space::XS);
                    ui.horizontal(|ui| {
                        let dark_name = theme_display_name(&self.settings.dark_theme_id);
                        let light_name = theme_display_name(&self.settings.light_theme_id);
                        ui.vertical(|ui| {
                            ui.label("Custom Themes");
                            ui.label(
                                RichText::new(format!("Dark: {dark_name}  ·  Light: {light_name}"))
                                    .font(FontId::proportional(TextSize::XS))
                                    .color(p.text_dim),
                            );
                        });
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.button("Browse Themes / Open VSX…").pointer().clicked() {
                                close = true;
                                self.theme_browser.open = true;
                            }
                        });
                    });
                });

                ui.add_space(Space::SM);

                // Diff view section.
                section_card(ui, &p, "DIFF VIEW", |ui| {
                    ui.horizontal(|ui| {
                        ui.label("Default diff layout");
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            for (label, split) in [("Side-by-Side", true), ("Inline (Unified)", false)] {
                                let active = self.settings.diff_side_by_side == split;
                                if segmented_button(ui, &p, label, active).clicked() {
                                    self.settings.set_diff_side_by_side(split);
                                    ctx.data_mut(|d| {
                                        d.insert_temp(Id::unique("diff-split"), split);
                                    });
                                }
                            }
                        });
                    });
                    ui.add_space(Space::XS);
                    let mut open_new_tab = self.settings.open_diffs_in_new_tab;
                    if ui
                        .checkbox(&mut open_new_tab, "Open diffs in new tab").pointer()
                        .on_hover_text(
                            "When off, clicking a file opens it in a single preview tab (italic). \
                             Ctrl+Click or Middle-click always opens a permanent tab.",
                        )
                        .changed()
                    {
                        self.settings.set_open_diffs_in_new_tab(open_new_tab);
                    }
                });

                ui.add_space(Space::SM);

                // File lists section.
                section_card(ui, &p, "FILE LISTS", |ui| {
                    ui.horizontal(|ui| {
                        ui.label("Source Control files");
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            for (label, flat) in [("Flat list", true), ("Folder tree", false)] {
                                let active = self.config.flat_changes == flat;
                                if segmented_button(ui, &p, label, active).clicked() {
                                    self.config.flat_changes = flat;
                                    self.save_config();
                                }
                            }
                        });
                    });
                    ui.add_space(Space::XS);
                    ui.horizontal(|ui| {
                        ui.label("Commit details files");
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            for (label, tree) in [("Flat list", false), ("Folder tree", true)] {
                                let active = self.settings.details_tree == tree;
                                if segmented_button(ui, &p, label, active).clicked() {
                                    self.settings.set_details_tree(tree);
                                }
                            }
                        });
                    });
                    if let Some(w) = self.settings.details_split_width {
                        ui.add_space(Space::XS);
                        ui.horizontal(|ui| {
                            ui.label("Commit files pane width");
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if ui.small_button("Reset").clicked() {
                                    self.settings.set_details_split_width(None);
                                }
                                ui.label(
                                    RichText::new(format!("{w:.0} px"))
                                        .monospace()
                                        .color(p.text_dim),
                                );
                            });
                        });
                    }
                });

                ui.add_space(Space::SM);

                // Commit section.
                section_card(ui, &p, "COMMIT", |ui| {
                    ui.horizontal(|ui| {
                        ui.label("Commit button")
                            .on_hover_text(
                                "Fast (Normal) commits immediately when clicking the main Commit button. \
                                 Advanced opens the commit options dialog (author, date/time, sign-off, hooks, signing).",
                            );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            for mode in CommitButtonMode::ALL.into_iter().rev() {
                                let active = self.settings.commit_button_mode == mode;
                                if segmented_button(ui, &p, mode.label(), active).clicked() {
                                    self.settings.set_commit_button_mode(mode);
                                }
                            }
                        });
                    });
                });

                ui.add_space(Space::SM);

                // Keyboard shortcuts section.
                section_card(ui, &p, "KEYBOARD SHORTCUTS", |ui| {
                    ui.horizontal(|ui| {
                        ui.label("Keybindings");
                        let custom_count = self.settings.custom_shortcuts.len();
                        if custom_count > 0 {
                            ui.label(
                                RichText::new(format!("{custom_count} customized"))
                                    .font(FontId::proportional(TextSize::XS))
                                    .color(p.accent),
                            );
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui
                                .add(egui::Button::new("Keybindings…").min_size(vec2(120.0, 24.0)))
                                .clicked()
                            {
                                modal.keybindings = Some(KeybindingsModal::default());
                            }
                        });
                    });
                });

                ui.add_space(Space::SM);

                // Azure DevOps section.
                ui.label(
                    RichText::new("AZURE DEVOPS")
                        .font(semibold(TextSize::SM))
                        .color(p.text_dim),
                );
                ui.add_space(Space::XS);
                ui.horizontal(|ui| {
                    ui.label("Host");
                    ui.add(
                        egui::TextEdit::singleline(&mut modal.azure_host)
                            .hint_text("dev.azure.com")
                            .desired_width(145.0),
                    );
                    ui.label("Org");
                    ui.add(
                        egui::TextEdit::singleline(&mut modal.azure_org)
                            .hint_text("organization")
                            .desired_width(145.0),
                    );
                });
                ui.add_space(Space::XS);
                ui.horizontal(|ui| {
                    ui.label("PAT");
                    ui.add(
                        egui::TextEdit::singleline(&mut modal.azure_pat)
                            .password(true)
                            .hint_text("Personal Access Token (stored in Windows Credential Manager)")
                            .desired_width(250.0),
                    );
                    let has_org = !modal.azure_host.trim().is_empty() && !modal.azure_org.trim().is_empty();
                    if ui
                        .add_enabled(has_org && !modal.azure_pat.trim().is_empty(), egui::Button::new("Save PAT"))
                        .clicked()
                    {
                        match azure::auth::save_pat(&modal.azure_host, &modal.azure_org, &modal.azure_pat) {
                            Ok(()) => {
                                modal.azure_pat.clear();
                                modal.azure_msg = Some((false, "PAT saved to Windows Credential Manager.".into()));
                                self.refresh_azure();
                            }
                            Err(e) => modal.azure_msg = Some((true, e)),
                        }
                    }
                    if has_org
                        && azure::auth::has_saved_pat(&modal.azure_host, &modal.azure_org)
                        && ui.button("Clear").clicked()
                    {
                        match azure::auth::delete_pat(&modal.azure_host, &modal.azure_org) {
                            Ok(()) => {
                                modal.azure_msg = Some((false, "Saved PAT removed.".into()));
                                self.refresh_azure();
                            }
                            Err(e) => modal.azure_msg = Some((true, e)),
                        }
                    }
                });
                if let Some((err, msg)) = &modal.azure_msg {
                    ui.label(
                        RichText::new(msg)
                            .font(FontId::proportional(TextSize::XS))
                            .color(if *err { p.deleted } else { p.added }),
                    );
                }
                ui.add_space(Space::XS);
                ui.horizontal(|ui| {
                    ui.label("On-prem hosts");
                    let resp = ui.add(
                        egui::TextEdit::singleline(&mut modal.azure_custom_hosts)
                            .hint_text("devops.company.local, tfs.internal")
                            .desired_width(290.0),
                    );
                    if resp.lost_focus() || ui.button("Apply").clicked() {
                        let hosts = modal
                            .azure_custom_hosts
                            .split([',', ';'])
                            .map(|s| s.trim().to_string())
                            .filter(|s| !s.is_empty())
                            .collect();
                        self.settings.set_azure_custom_hosts(hosts);
                        ctx.data_mut(|d| {
                            d.insert_temp(
                                egui::Id::unique("azure-custom-hosts"),
                                self.settings.azure_custom_hosts.clone(),
                            );
                        });
                        if let Some(repo) = self.selected().cloned() {
                            self.jobs
                                .detect_azure_repo(repo, self.settings.azure_custom_hosts.clone());
                        }
                    }
                });

                ui.add_space(Space::MD);
                ui.separator();
                ui.add_space(Space::SM);

                // GitHub section.
                ui.label(
                    RichText::new("GITHUB")
                        .font(semibold(TextSize::XS))
                        .color(p.text_dim),
                );
                ui.add_space(Space::SM);
                ui.horizontal(|ui| {
                    ui.label("Host");
                    ui.add(
                        egui::TextEdit::singleline(&mut modal.github_host)
                            .hint_text("github.com")
                            .desired_width(170.0),
                    );
                });
                ui.add_space(Space::XS);
                ui.horizontal(|ui| {
                    ui.label("Token");
                    ui.add(
                        egui::TextEdit::singleline(&mut modal.github_token)
                            .password(true)
                            .hint_text("ghp_… / github_pat_… (or use gh auth login)")
                            .desired_width(250.0),
                    );
                    let has_host = !modal.github_host.trim().is_empty();
                    if ui
                        .add_enabled(
                            has_host && !modal.github_token.trim().is_empty(),
                            egui::Button::new("Save Token"),
                        )
                        .clicked()
                    {
                        match github::auth::save_token(&modal.github_host, &modal.github_token) {
                            Ok(()) => {
                                modal.github_token.clear();
                                modal.github_msg =
                                    Some((false, "Token saved to Windows Credential Manager.".into()));
                                self.refresh_github();
                            }
                            Err(e) => modal.github_msg = Some((true, e)),
                        }
                    }
                    if has_host
                        && github::auth::has_saved_token(&modal.github_host)
                        && ui.button("Remove").clicked()
                    {
                        match github::auth::delete_token(&modal.github_host) {
                            Ok(()) => {
                                modal.github_msg = Some((false, "Saved token removed.".into()));
                                self.refresh_github();
                            }
                            Err(e) => modal.github_msg = Some((true, e)),
                        }
                    }
                });
                if let Some((err, msg)) = &modal.github_msg {
                    ui.label(
                        RichText::new(msg)
                            .font(FontId::proportional(TextSize::XS))
                            .color(if *err { p.deleted } else { p.added }),
                    );
                }
                ui.add_space(Space::XS);
                ui.horizontal(|ui| {
                    ui.label("Enterprise hosts");
                    let resp = ui.add(
                        egui::TextEdit::singleline(&mut modal.github_custom_hosts)
                            .hint_text("github.company.local, git.internal")
                            .desired_width(290.0),
                    );
                    if resp.lost_focus() || ui.button("Apply").clicked() {
                        let hosts = modal
                            .github_custom_hosts
                            .split([',', ';'])
                            .map(|s| s.trim().to_string())
                            .filter(|s| !s.is_empty())
                            .collect();
                        self.settings.set_github_custom_hosts(hosts);
                        ctx.data_mut(|d| {
                            d.insert_temp(
                                egui::Id::unique("github-custom-hosts"),
                                self.settings.github_custom_hosts.clone(),
                            );
                        });
                        if let Some(repo) = self.selected().cloned() {
                            self.jobs
                                .detect_github_repo(repo, self.settings.github_custom_hosts.clone());
                        }
                    }
                });

                });
                ui.add_space(Space::SM);
                ui.separator();
                ui.add_space(Space::XS);
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(concat!("NightGit v", env!("CARGO_PKG_VERSION"), " · Saved to SQLite (settings.db)"))
                            .font(FontId::proportional(TextSize::XS))
                            .color(p.text_dim),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if widgets::primary_button(ui, "Done", 84.0).clicked() {
                            close = true;
                        }
                    });
                });
            });

        if open && !close {
            self.settings_modal = Some(modal);
        }
    }

    fn keybindings_ui(
        &mut self,
        ctx: &egui::Context,
        p: &crate::theme::Palette,
        kb: &mut KeybindingsModal,
    ) -> bool {
        let mut open = true;
        let mut close = false;

        if let Some(action) = kb.recording {
            if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape)) {
                kb.recording = None;
            } else if let Some(binding) = capture_key_press(ctx) {
                self.settings.set_shortcut(action, binding);
                kb.recording = None;
            }
        } else if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape)) {
            close = true;
        }

        let rect = ctx.content_rect();
        egui::Area::new(Id::unique("keybindings-backdrop"))
            .order(egui::Order::Middle)
            .fixed_pos(rect.min)
            .show(ctx, |ui| {
                let r = ui.allocate_response(rect.size(), egui::Sense::click());
                ui.painter().rect_filled(rect, 0.0, Color32::from_black_alpha(150));
                if r.clicked() && kb.recording.is_none() {
                    close = true;
                }
            });

        let modal_size = (rect.size() - vec2(32.0, 32.0)).max(vec2(560.0, 400.0));
        egui::Window::new("Keybindings")
            .id(Id::unique("keybindings-window"))
            .order(egui::Order::Foreground)
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0))
            .fixed_size(modal_size)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    let filter_resp = ui.add(
                        egui::TextEdit::singleline(&mut kb.filter)
                            .hint_text("Filter keybindings…")
                            .desired_width(280.0),
                    );
                    crate::ui::widgets::active_filter_border(
                        ui,
                        &filter_resp,
                        !kb.filter.trim().is_empty(),
                    );
                    if !kb.filter.is_empty() && ui.button("Clear").clicked() {
                        kb.filter.clear();
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let any_custom = !self.settings.custom_shortcuts.is_empty();
                        if ui
                            .add_enabled(any_custom, egui::Button::new("Reset all"))
                            .clicked()
                        {
                            self.settings.reset_all_shortcuts();
                            kb.recording = None;
                        }
                    });
                });
                ui.add_space(Space::SM);
                ui.separator();
                ui.add_space(Space::XS);

                let needle = kb.filter.trim().to_lowercase();
                let list_h = (ui.available_height() - 42.0).max(200.0);
                egui::ScrollArea::vertical()
                    .id_salt("fullscreen-keybindings")
                    .max_height(list_h)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        for action in ShortcutAction::ALL {
                            let binding = self.settings.binding(action);
                            if !needle.is_empty()
                                && !action.label().to_lowercase().contains(&needle)
                                && !binding.format().to_lowercase().contains(&needle)
                            {
                                continue;
                            }
                            let is_rec = kb.recording == Some(action);
                            let custom = self.settings.is_customized(action);
                            ui.horizontal(|ui| {
                                ui.set_height(32.0);
                                ui.label(action.label());
                                if custom {
                                    ui.label(
                                        RichText::new("modified")
                                            .font(FontId::proportional(TextSize::XS))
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
                                                kb.recording = None;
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
                                        .min_size(vec2(148.0, 24.0));
                                        if ui
                                            .add(btn)
                                            .on_hover_text("Click and press a new key combination")
                                            .clicked()
                                        {
                                            kb.recording =
                                                if is_rec { None } else { Some(action) };
                                        }
                                    },
                                );
                            });
                            ui.separator();
                        }
                    });

                ui.add_space(Space::SM);
                ui.horizontal(|ui| {
                    let hint = if kb.recording.is_some() {
                        "Press a new key combination · Esc to cancel"
                    } else {
                        "Saved to SQLite (settings.db)"
                    };
                    ui.label(
                        RichText::new(hint)
                            .font(FontId::proportional(TextSize::XS))
                            .color(p.text_dim),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if widgets::primary_button(ui, "Done", 76.0).clicked() {
                            close = true;
                        }
                    });
                });
            });

        open && !close
    }
}

fn section_card(
    ui: &mut egui::Ui,
    p: &crate::theme::Palette,
    title: &str,
    add: impl FnOnce(&mut egui::Ui),
) {
    ui.label(
        RichText::new(title)
            .font(semibold(TextSize::XS))
            .color(p.text_dim),
    );
    ui.add_space(Space::XS);
    Frame::new()
        .fill(p.panel_bg)
        .stroke(Stroke::new(1.0, p.border))
        .corner_radius(Radius::LG)
        .inner_margin(Margin::symmetric(12, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui);
        });
}

fn segmented_button(
    ui: &mut egui::Ui,
    p: &crate::theme::Palette,
    label: &str,
    active: bool,
) -> egui::Response {
    let text = if active {
        RichText::new(label)
            .font(semibold(TextSize::SM))
            .color(p.text)
    } else {
        RichText::new(label)
            .font(FontId::proportional(TextSize::SM))
            .color(p.text_dim)
    };
    let mut btn = egui::Button::new(text)
        .corner_radius(Radius::MD)
        .min_size(vec2(0.0, 24.0));
    if active {
        btn = btn
            .fill(p.selected)
            .stroke(Stroke::new(1.0, p.accent.gamma_multiply(0.75)));
    } else {
        btn = btn
            .fill(p.bg)
            .stroke(Stroke::new(1.0, p.border));
    }
    ui.add(btn).pointer()
}

fn theme_display_name(id: &str) -> String {
    match id {
        "builtin:dark" => "NightGit Dark".to_string(),
        "builtin:light" => "NightGit Light".to_string(),
        other => {
            if let Some(dir) = crate::vscode_theme::themes_dir() {
                if let Some(entry) = crate::vscode_theme::list_installed_themes(&dir)
                    .into_iter()
                    .find(|e| e.id == other)
                {
                    return entry.name;
                }
            }
            other.to_string()
        }
    }
}
