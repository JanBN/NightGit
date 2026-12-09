//! Git Activity / Command Console: live log of executed git commands, durations, and raw output.
use crate::ui::widgets::Pointer as _;
use crate::theme::{Radius, Space, TextSize};
use crate::app::App;
use crate::git::{self, GitCommandEntry};
use crate::theme::Palette;
use crate::ui::fonts::semibold;
use crate::ui::widgets::{self, Icon};
use egui::{Color32, FontId, RichText, Sense, vec2};

#[derive(Default)]
pub struct ConsoleState {
    pub open: bool,
    pub filter: String,
    pub only_errors: bool,
    pub writes_only: bool,
    pub selected_id: Option<u64>,
    cached_seq: u64,
    cached_entries: Vec<GitCommandEntry>,
}

impl ConsoleState {
    pub fn refresh_cache(&mut self) {
        let seq = git::command_log_seq();
        if seq != self.cached_seq {
            self.cached_seq = seq;
            self.cached_entries = git::command_log();
        }
    }

    pub fn error_count(&mut self) -> usize {
        self.refresh_cache();
        self.cached_entries.iter().filter(|e| e.error.is_some()).count()
    }
}

impl App {
    pub(crate) fn console_ui(&mut self, ui: &mut egui::Ui) {
        let p = Palette::of(ui);
        self.console.refresh_cache();

        let mut close = false;
        let mut clear = false;

        ui.horizontal(|ui| {
            ui.label(
                RichText::new("GIT ACTIVITY CONSOLE")
                    .font(semibold(TextSize::SM))
                    .color(p.text_dim),
            );
            ui.add_space(Space::SM);
            let filter_resp = ui.add(
                egui::TextEdit::singleline(&mut self.console.filter)
                    .hint_text("Filter commands…")
                    .desired_width(180.0),
            );
            widgets::active_filter_border(ui, &filter_resp, !self.console.filter.trim().is_empty());
            ui.checkbox(&mut self.console.writes_only, "Writes only").pointer()
                .on_hover_text("Hide read-only polling commands (status, log, diff)");
            ui.checkbox(&mut self.console.only_errors, "Errors only").pointer();

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                close = widgets::icon_button(ui, Icon::Close, "Hide Console").clicked();
                if ui.small_button("Clear").clicked() {
                    clear = true;
                }
                ui.label(
                    RichText::new(format!("{} commands", self.console.cached_entries.len()))
                        .font(FontId::proportional(TextSize::XS))
                        .color(p.text_dim),
                );
            });
        });

        if close {
            self.console.open = false;
            return;
        }
        if clear {
            git::clear_command_log();
            self.console.selected_id = None;
            self.console.refresh_cache();
        }

        ui.separator();

        let query = self.console.filter.trim().to_ascii_lowercase();
        let filtered: Vec<&GitCommandEntry> = self
            .console
            .cached_entries
            .iter()
            .rev()
            .filter(|e| !self.console.only_errors || e.error.is_some())
            .filter(|e| !self.console.writes_only || !e.read_only)
            .filter(|e| {
                query.is_empty()
                    || e.command.to_ascii_lowercase().contains(&query)
                    || e.repo_name.to_ascii_lowercase().contains(&query)
            })
            .collect();

        let selected = self
            .console
            .selected_id
            .and_then(|id| filtered.iter().copied().find(|e| e.id == id))
            .or_else(|| filtered.first().copied())
            .cloned();

        let list_width = (ui.available_width() * 0.56).clamp(260.0, 760.0);
        let height = ui.available_height();

        ui.horizontal_top(|ui| {
            ui.allocate_ui_with_layout(
                vec2(list_width, height),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    ui.set_min_size(vec2(list_width, height));
                    if filtered.is_empty() {
                        widgets::empty_state(
                            ui,
                            "No matching git commands",
                            "Commands executed by NightGit appear here with timing and output.",
                        );
                        return;
                    }
                    egui::ScrollArea::vertical()
                        .id_salt("console-list")
                        .auto_shrink([false, false])
                        .show_rows(ui, 22.0, filtered.len(), |ui, range| {
                            for entry in &filtered[range] {
                                let is_sel = selected.as_ref().is_some_and(|s| s.id == entry.id);
                                let (rect, resp) = ui.allocate_exact_size(
                                    vec2(ui.available_width(), 22.0),
                                    Sense::click(),
                                );
                                let resp = resp.pointer();
                                if is_sel {
                                    ui.painter().rect_filled(rect, Radius::SM, p.selected);
                                } else if resp.hovered() {
                                    ui.painter().rect_filled(rect, Radius::SM, p.hover);
                                }
                                if resp.clicked() {
                                    self.console.selected_id = Some(entry.id);
                                }

                                let ok = entry.error.is_none();
                                let badge_col = if ok { p.added } else { p.deleted };
                                let mut x = rect.min.x + 6.0;
                                let cy = rect.center().y;

                                // Status dot
                                ui.painter().circle_filled(egui::pos2(x + 3.0, cy), 3.5, badge_col);
                                x += 12.0;

                                // Timestamp
                                let galley = ui.painter().layout_no_wrap(
                                    entry.timestamp_hms.clone(),
                                    FontId::monospace(TextSize::XS),
                                    p.text_dim,
                                );
                                ui.painter().galley(
                                    egui::pos2(x, cy - galley.size().y * 0.5),
                                    galley,
                                    Color32::TRANSPARENT,
                                );
                                x += 62.0;

                                // Repo badge
                                let repo_g = ui.painter().layout_no_wrap(
                                    entry.repo_name.clone(),
                                    FontId::proportional(TextSize::XS),
                                    p.accent,
                                );
                                let rw = repo_g.size().x.min(110.0);
                                ui.painter().galley(
                                    egui::pos2(x, cy - repo_g.size().y * 0.5),
                                    repo_g,
                                    Color32::TRANSPARENT,
                                );
                                x += rw + 8.0;

                                // Duration on right
                                let dur_str = format!("{} ms", entry.duration_ms);
                                let dur_g = ui.painter().layout_no_wrap(
                                    dur_str,
                                    FontId::monospace(TextSize::XS),
                                    p.text_dim,
                                );
                                let dur_x = (rect.max.x - dur_g.size().x - 6.0).max(x + 20.0);
                                ui.painter().galley(
                                    egui::pos2(dur_x, cy - dur_g.size().y * 0.5),
                                    dur_g,
                                    Color32::TRANSPARENT,
                                );

                                // Command text clipped before duration
                                let cmd_clip = egui::Rect::from_min_max(
                                    egui::pos2(x, rect.min.y),
                                    egui::pos2((dur_x - 8.0).max(x), rect.max.y),
                                );
                                let cmd_col = if ok { p.text } else { p.deleted };
                                let cmd_g = ui.painter().layout_no_wrap(
                                    entry.command.clone(),
                                    FontId::monospace(TextSize::XS),
                                    cmd_col,
                                );
                                ui.painter().with_clip_rect(cmd_clip).galley(
                                    egui::pos2(x, cy - cmd_g.size().y * 0.5),
                                    cmd_g,
                                    Color32::TRANSPARENT,
                                );
                            }
                        });
                },
            );

            ui.separator();

            ui.vertical(|ui| {
                if let Some(entry) = selected {
                    ui.horizontal(|ui| {
                        let status_text = if entry.exit_code == 0 {
                            format!("exit 0 · {} ms", entry.duration_ms)
                        } else {
                            format!("exit {} · {} ms", entry.exit_code, entry.duration_ms)
                        };
                        let col = if entry.error.is_none() { p.added } else { p.deleted };
                        ui.label(RichText::new(status_text).font(semibold(TextSize::SM)).color(col));
                        ui.label(
                            RichText::new(if entry.read_only { "read-only" } else { "write" })
                                .font(FontId::proportional(TextSize::XS))
                                .color(p.text_dim),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.small_button("Copy command").clicked() {
                                ui.ctx().copy_text(entry.command.clone());
                            }
                            if !entry.output.is_empty() && ui.small_button("Copy output").clicked() {
                                ui.ctx().copy_text(entry.output.clone());
                            }
                        });
                    });
                    ui.label(
                        RichText::new(&entry.command)
                            .font(FontId::monospace(TextSize::SM))
                            .color(p.text),
                    );
                    ui.add_space(Space::XS);
                    egui::ScrollArea::both()
                        .id_salt(("console-out", entry.id))
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            let body = if entry.output.is_empty() {
                                "(no output)".to_string()
                            } else {
                                entry.output.clone()
                            };
                            ui.add(
                                egui::TextEdit::multiline(&mut body.as_str())
                                    .font(FontId::monospace(TextSize::XS))
                                    .desired_width(f32::INFINITY),
                            );
                        });
                } else {
                    widgets::empty_state(
                        ui,
                        "Select a command",
                        "Click any command on the left to inspect its output.",
                    );
                }
            });
        });
    }
}
