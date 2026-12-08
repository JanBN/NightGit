//! Repository tabs bar: switch between multiple open repositories with dirty/ahead indicators.
use crate::app::{App, repo_name};
use crate::theme::Palette;
use crate::ui::fonts::semibold;
use egui::{Color32, CursorIcon, FontId, Key, Modifiers, Rect, Sense, Stroke, pos2, vec2};
use std::path::PathBuf;

impl App {
    pub(crate) fn ensure_tab(&mut self, path: &PathBuf) {
        if !self.open_tabs.contains(path) {
            self.open_tabs.push(path.clone());
        }
    }

    pub(crate) fn close_tab(&mut self, ctx: &egui::Context, path: &PathBuf) {
        let Some(idx) = self.open_tabs.iter().position(|p| p == path) else {
            return;
        };
        if self.open_tabs.len() <= 1 {
            return;
        }
        let was_selected = self.selected() == Some(path);
        self.open_tabs.remove(idx);
        if was_selected {
            let next_idx = idx.min(self.open_tabs.len().saturating_sub(1));
            if let Some(next) = self.open_tabs.get(next_idx).cloned() {
                self.select(ctx, next);
            }
        }
    }

    pub(crate) fn cycle_tab(&mut self, ctx: &egui::Context, reverse: bool) {
        if self.open_tabs.len() <= 1 {
            return;
        }
        let cur = self
            .selected()
            .and_then(|s| self.open_tabs.iter().position(|p| p == s))
            .unwrap_or(0);
        let len = self.open_tabs.len();
        let next = if reverse { (cur + len - 1) % len } else { (cur + 1) % len };
        if let Some(path) = self.open_tabs.get(next).cloned() {
            self.select(ctx, path);
        }
    }

    pub(crate) fn handle_tab_shortcuts(&mut self, ctx: &egui::Context) {
        if self.dialog.is_some()
            || self.switcher.is_some()
            || self.settings_modal.is_some()
            || self.command_palette.is_some()
        {
            return;
        }
        let reverse = ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::Tab));
        if reverse {
            self.cycle_tab(ctx, true);
            return;
        }
        let forward = ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Tab));
        if forward {
            self.cycle_tab(ctx, false);
        }
    }

    pub(crate) fn repo_tabs_ui(&mut self, ui: &mut egui::Ui) {
        self.open_tabs.retain(|p| self.repos.contains_key(p));
        if let Some(sel) = self.selected().cloned() {
            self.ensure_tab(&sel);
        }
        if self.open_tabs.is_empty() {
            return;
        }

        let p = Palette::of(ui);
        let ctx = ui.ctx().clone();
        let selected = self.selected().cloned();
        let can_close = self.open_tabs.len() > 1;
        let mut to_select: Option<PathBuf> = None;
        let mut to_close: Option<PathBuf> = None;

        egui::ScrollArea::horizontal()
            .id_salt("repo-tabs-scroll")
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    for path in &self.open_tabs {
                        let is_active = selected.as_ref() == Some(path);
                        let state = self.repos.get(path);
                        let name = repo_name(path);

                        let (dirty, ahead, behind) = state
                            .and_then(|s| s.status.as_ref())
                            .map(|st| (st.change_count() > 0, st.ahead, st.behind))
                            .unwrap_or((false, 0, 0));

                        let font = if is_active { semibold(12.0) } else { FontId::proportional(12.0) };
                        let title_g = ui.painter().layout_no_wrap(
                            name,
                            font,
                            if is_active { p.text } else { p.text_dim },
                        );
                        let sync_text = match (ahead, behind) {
                            (0, 0) => String::new(),
                            (a, 0) => format!(" ↑{a}"),
                            (0, b) => format!(" ↓{b}"),
                            (a, b) => format!(" ↑{a}↓{b}"),
                        };
                        let sync_w = if sync_text.is_empty() {
                            0.0
                        } else {
                            ui.painter()
                                .layout_no_wrap(sync_text.clone(), FontId::proportional(10.5), p.accent)
                                .size()
                                .x
                        };
                        let dirty_w = if dirty { 10.0 } else { 0.0 };
                        let close_w = if can_close { 18.0 } else { 0.0 };
                        let w = (12.0 + title_g.size().x + dirty_w + sync_w + close_w + 8.0).max(70.0);
                        let (rect, resp) = ui.allocate_exact_size(vec2(w, 26.0), Sense::click());

                        let bg = if is_active {
                            p.bg
                        } else if resp.hovered() {
                            p.hover
                        } else {
                            Color32::TRANSPARENT
                        };
                        ui.painter().rect_filled(rect, 4.0, bg);
                        if is_active {
                            ui.painter().hline(
                                rect.x_range(),
                                rect.bottom() - 1.0,
                                Stroke::new(2.0, p.accent),
                            );
                        }

                        let mut x = rect.left() + 10.0;
                        let cy = rect.center().y;
                        ui.painter().galley(
                            pos2(x, cy - title_g.size().y * 0.5),
                            title_g.clone(),
                            Color32::TRANSPARENT,
                        );
                        x += title_g.size().x;

                        if dirty {
                            ui.painter().circle_filled(pos2(x + 6.0, cy), 3.0, p.modified);
                            x += 10.0;
                        }
                        if !sync_text.is_empty() {
                            let sg = ui.painter().layout_no_wrap(
                                sync_text,
                                FontId::proportional(10.5),
                                p.accent,
                            );
                            ui.painter().galley(
                                pos2(x + 2.0, cy - sg.size().y * 0.5),
                                sg,
                                Color32::TRANSPARENT,
                            );
                        }

                        let mut close_clicked = false;
                        if can_close && (is_active || resp.hovered()) {
                            let close_rect = Rect::from_center_size(
                                pos2(rect.right() - 11.0, cy),
                                vec2(14.0, 14.0),
                            );
                            let close_resp = ui.interact(
                                close_rect,
                                ui.scope_id().with(("tab-close", path)),
                                Sense::click(),
                            );
                            let col = if close_resp.hovered() { p.text } else { p.text_dim };
                            if close_resp.hovered() {
                                ui.painter().rect_filled(close_rect, 3.0, p.hover);
                            }
                            ui.painter().text(
                                close_rect.center(),
                                egui::Align2::CENTER_CENTER,
                                "×",
                                FontId::proportional(13.0),
                                col,
                            );
                            if close_resp.clicked() {
                                close_clicked = true;
                                to_close = Some(path.clone());
                            }
                        }

                        if !close_clicked {
                            if resp.middle_clicked() && can_close {
                                to_close = Some(path.clone());
                            } else if resp.clicked() && !is_active {
                                to_select = Some(path.clone());
                            }
                        }
                        let _ = resp
                            .on_hover_cursor(CursorIcon::PointingHand)
                            .on_hover_text(path.display().to_string());
                    }
                });
            });

        if let Some(path) = to_close {
            self.close_tab(&ctx, &path);
        } else if let Some(path) = to_select {
            self.select(&ctx, path);
        }
    }
}
