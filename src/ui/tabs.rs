//! Repository tabs bar: pinning, drag-and-drop reordering, context menu actions,
//! dirty/ahead indicators, keyboard shortcuts, and tab overflow menu.
use crate::app::{App, repo_name};
use crate::config::TabEntry;
use crate::theme::Palette;
use crate::ui::fonts::semibold;
use egui::{
    Align, Color32, CornerRadius, CursorIcon, FontId, Key, Modifiers, Order, Rect, Sense, Stroke,
    pos2, vec2,
};
use std::path::{Path, PathBuf};

const MAX_CLOSED_TABS: usize = 20;

enum TabAction {
    Select(PathBuf),
    Close(PathBuf),
    TogglePin(PathBuf),
    CloseOthers(PathBuf),
    CloseLeft(PathBuf),
    CloseRight(PathBuf),
    CloseUnpinned,
    ReopenClosed,
    MoveBy(PathBuf, isize),
    CopyPath(PathBuf),
}

impl App {
    pub(crate) fn sync_tabs_config(&mut self) {
        if self.config.open_tabs != self.open_tabs {
            self.config.open_tabs = self.open_tabs.clone();
            self.save_config();
        }
    }

    pub(crate) fn tab_index(&self, path: &Path) -> Option<usize> {
        self.open_tabs.iter().position(|t| t.path == path)
    }

    pub(crate) fn is_tab_pinned(&self, path: &Path) -> bool {
        self.open_tabs
            .iter()
            .find(|t| t.path == path)
            .is_some_and(|t| t.pinned)
    }

    pub(crate) fn pinned_tab_count(&self) -> usize {
        self.open_tabs.iter().filter(|t| t.pinned).count()
    }

    pub(crate) fn ensure_tab(&mut self, path: &PathBuf) {
        if !self.open_tabs.iter().any(|t| &t.path == path) {
            self.open_tabs.push(TabEntry {
                path: path.clone(),
                pinned: false,
            });
            self.sync_tabs_config();
        }
    }

    pub(crate) fn open_in_background_tab(&mut self, path: PathBuf) {
        let target = self.known_repo(&path).unwrap_or_else(|| {
            self.repos.insert(path.clone(), crate::app::RepoState::default());
            self.request_status(&path);
            path
        });
        self.ensure_tab(&target);
    }

    fn push_closed_tab(&mut self, path: PathBuf) {
        self.closed_tabs.retain(|p| p != &path);
        self.closed_tabs.push(path);
        if self.closed_tabs.len() > MAX_CLOSED_TABS {
            let overflow = self.closed_tabs.len() - MAX_CLOSED_TABS;
            self.closed_tabs.drain(0..overflow);
        }
    }

    pub(crate) fn reopen_closed_tab(&mut self, ctx: &egui::Context) {
        while let Some(path) = self.closed_tabs.pop() {
            if self.repos.contains_key(&path) && !self.open_tabs.iter().any(|t| t.path == path) {
                self.select(ctx, path);
                return;
            }
        }
    }

    pub(crate) fn close_tab(&mut self, ctx: &egui::Context, path: &PathBuf) {
        let Some(idx) = self.tab_index(path) else {
            return;
        };
        if self.open_tabs.len() <= 1 {
            return;
        }
        let was_selected = self.selected() == Some(path);
        let removed = self.open_tabs.remove(idx);
        self.push_closed_tab(removed.path);
        if was_selected {
            let next_idx = idx.min(self.open_tabs.len().saturating_sub(1));
            if let Some(next) = self.open_tabs.get(next_idx).map(|t| t.path.clone()) {
                self.select(ctx, next);
            }
        }
        self.sync_tabs_config();
    }

    pub(crate) fn toggle_pin_tab(&mut self, path: &PathBuf) {
        let Some(idx) = self.tab_index(path) else {
            return;
        };
        let mut entry = self.open_tabs.remove(idx);
        entry.pinned = !entry.pinned;
        // Both pinning (end of pinned section) and unpinning (start of unpinned section)
        // place the tab right at the boundary of the pinned group.
        let boundary = self.open_tabs.iter().filter(|t| t.pinned).count();
        self.open_tabs.insert(boundary, entry);
        self.sync_tabs_config();
    }

    pub(crate) fn close_other_tabs(&mut self, ctx: &egui::Context, keep: &PathBuf) {
        let selected_before = self.selected().cloned();
        let mut closed = Vec::new();
        self.open_tabs.retain(|t| {
            let stay = t.pinned || &t.path == keep;
            if !stay {
                closed.push(t.path.clone());
            }
            stay
        });
        for p in closed {
            self.push_closed_tab(p);
        }
        if let Some(sel) = selected_before {
            if !self.open_tabs.iter().any(|t| t.path == sel) {
                self.select(ctx, keep.clone());
            }
        }
        self.sync_tabs_config();
    }

    pub(crate) fn close_tabs_to_left(&mut self, ctx: &egui::Context, target: &PathBuf) {
        let Some(idx) = self.tab_index(target) else {
            return;
        };
        let selected_before = self.selected().cloned();
        let mut closed = Vec::new();
        let mut cur = 0;
        self.open_tabs.retain(|t| {
            let i = cur;
            cur += 1;
            let stay = i >= idx || t.pinned;
            if !stay {
                closed.push(t.path.clone());
            }
            stay
        });
        for p in closed {
            self.push_closed_tab(p);
        }
        if let Some(sel) = selected_before {
            if !self.open_tabs.iter().any(|t| t.path == sel) {
                self.select(ctx, target.clone());
            }
        }
        self.sync_tabs_config();
    }

    pub(crate) fn close_tabs_to_right(&mut self, ctx: &egui::Context, target: &PathBuf) {
        let Some(idx) = self.tab_index(target) else {
            return;
        };
        let selected_before = self.selected().cloned();
        let mut closed = Vec::new();
        let mut cur = 0;
        self.open_tabs.retain(|t| {
            let i = cur;
            cur += 1;
            let stay = i <= idx || t.pinned;
            if !stay {
                closed.push(t.path.clone());
            }
            stay
        });
        for p in closed {
            self.push_closed_tab(p);
        }
        if let Some(sel) = selected_before {
            if !self.open_tabs.iter().any(|t| t.path == sel) {
                self.select(ctx, target.clone());
            }
        }
        self.sync_tabs_config();
    }

    pub(crate) fn close_unpinned_tabs(&mut self, ctx: &egui::Context) {
        let has_pinned = self.open_tabs.iter().any(|t| t.pinned);
        let selected_before = self.selected().cloned();
        let fallback_keep = if !has_pinned {
            selected_before
                .clone()
                .or_else(|| self.open_tabs.first().map(|t| t.path.clone()))
        } else {
            None
        };
        let mut closed = Vec::new();
        self.open_tabs.retain(|t| {
            let stay = t.pinned || fallback_keep.as_ref() == Some(&t.path);
            if !stay {
                closed.push(t.path.clone());
            }
            stay
        });
        for p in closed {
            self.push_closed_tab(p);
        }
        if let Some(sel) = selected_before {
            if !self.open_tabs.iter().any(|t| t.path == sel) {
                if let Some(next) = self.open_tabs.first().map(|t| t.path.clone()) {
                    self.select(ctx, next);
                }
            }
        }
        self.sync_tabs_config();
    }

    pub(crate) fn move_tab(&mut self, path: &PathBuf, insert_idx: usize) {
        let Some(from_idx) = self.tab_index(path) else {
            return;
        };
        let pinned = self.open_tabs[from_idx].pinned;
        let pinned_count = self.pinned_tab_count();
        let (group_start, group_end) = if pinned {
            (0, pinned_count)
        } else {
            (pinned_count, self.open_tabs.len())
        };
        let clamped = insert_idx.clamp(group_start, group_end);
        let target = if from_idx < clamped {
            clamped.saturating_sub(1)
        } else {
            clamped
        };
        if target == from_idx {
            return;
        }
        let item = self.open_tabs.remove(from_idx);
        self.open_tabs.insert(target, item);
        self.sync_tabs_config();
    }

    pub(crate) fn move_tab_by(&mut self, path: &PathBuf, delta: isize) {
        let Some(idx) = self.tab_index(path) else {
            return;
        };
        let pinned = self.open_tabs[idx].pinned;
        let pinned_count = self.pinned_tab_count();
        let (group_start, group_end) = if pinned {
            (0, pinned_count)
        } else {
            (pinned_count, self.open_tabs.len())
        };
        let next = (idx as isize + delta).clamp(group_start as isize, (group_end - 1) as isize) as usize;
        if next == idx {
            return;
        }
        let item = self.open_tabs.remove(idx);
        self.open_tabs.insert(next, item);
        self.sync_tabs_config();
    }

    pub(crate) fn cycle_tab(&mut self, ctx: &egui::Context, reverse: bool) {
        if self.open_tabs.len() <= 1 {
            return;
        }
        let cur = self
            .selected()
            .and_then(|s| self.tab_index(s))
            .unwrap_or(0);
        let len = self.open_tabs.len();
        let next = if reverse { (cur + len - 1) % len } else { (cur + 1) % len };
        if let Some(path) = self.open_tabs.get(next).map(|t| t.path.clone()) {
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
            return;
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::T)) {
            self.reopen_closed_tab(ctx);
            return;
        }
        if !self.typing && ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::W)) {
            if let Some(sel) = self.selected().cloned() {
                if !self.is_tab_pinned(&sel) && self.open_tabs.len() > 1 {
                    self.close_tab(ctx, &sel);
                }
            }
        }
    }

    pub(crate) fn repo_tabs_ui(&mut self, ui: &mut egui::Ui) {
        let before_len = self.open_tabs.len();
        self.open_tabs.retain(|t| self.repos.contains_key(&t.path));
        if self.open_tabs.len() != before_len {
            self.sync_tabs_config();
        }
        if let Some(sel) = self.selected().cloned() {
            self.ensure_tab(&sel);
        }
        if self.open_tabs.is_empty() {
            return;
        }

        let p = Palette::of(ui);
        let ctx = ui.ctx().clone();
        let selected = self.selected().cloned();
        let total_tabs = self.open_tabs.len();
        let pinned_count = self.pinned_tab_count();
        let last_closed = self.closed_tabs.last().cloned();
        let mut action: Option<TabAction> = None;

        struct RenderedTab {
            idx: usize,
            path: PathBuf,
            pinned: bool,
            rect: Rect,
        }
        let mut rendered: Vec<RenderedTab> = Vec::with_capacity(total_tabs);
        let mut tab_bar_rect = Rect::NOTHING;
        let scroll_to_active = self.scroll_to_active_tab;
        self.scroll_to_active_tab = false;

        let tab_h = 32.0;

        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let list_btn_w = 28.0;
            let scroll_max_w = (ui.available_width() - list_btn_w - 4.0).max(80.0);

            ui.allocate_ui_with_layout(
                vec2(scroll_max_w, tab_h),
                egui::Layout::left_to_right(Align::BOTTOM),
                |ui| {
                    let scroll_out = egui::ScrollArea::horizontal()
                        .id_salt("repo-tabs-scroll")
                        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                        .show(ui, |ui| {
                            // Convert vertical mouse wheel to horizontal tab scrolling when hovering the bar.
                            let bar_rect = ui.max_rect();
                            if ui.rect_contains_pointer(bar_rect) {
                                let dy = ui.input(|i| i.smooth_scroll_delta.y);
                                if dy.abs() > 0.0 {
                                    ui.scroll_with_delta(vec2(dy, 0.0));
                                }
                            }

                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 2.0;
                                for (idx, tab) in self.open_tabs.iter().enumerate() {
                                    if idx == pinned_count && pinned_count > 0 && pinned_count < total_tabs {
                                        let (sep_rect, _) = ui.allocate_exact_size(vec2(8.0, tab_h), Sense::hover());
                                        ui.painter().vline(
                                            sep_rect.center().x,
                                            (sep_rect.top() + 7.0)..=(sep_rect.bottom() - 7.0),
                                            Stroke::new(1.0, p.border),
                                        );
                                    }

                                    let path = &tab.path;
                                    let pinned = tab.pinned;
                                    let is_active = selected.as_ref() == Some(path);
                                    let is_dragging_this = self.tab_drag.as_ref() == Some(path);
                                    let can_close_tab = !pinned && total_tabs > 1;
                                    let state = self.repos.get(path);
                                    let name = repo_name(path);

                                    let (branch_name, dirty, ahead, behind, change_count) = state
                                        .and_then(|s| s.status.as_ref())
                                        .map(|st| {
                                            (
                                                Some(st.head.clone()),
                                                st.change_count() > 0,
                                                st.ahead,
                                                st.behind,
                                                st.change_count(),
                                            )
                                        })
                                        .unwrap_or((None, false, 0, 0, 0));

                                    let font = if is_active { semibold(13.0) } else { FontId::proportional(13.0) };
                                    let text_col = if is_dragging_this {
                                        p.text_dim.gamma_multiply(0.45)
                                    } else if is_active {
                                        p.text
                                    } else {
                                        p.text_dim
                                    };
                                    let title_g = ui.painter().layout_no_wrap(name.clone(), font, text_col);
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
                                            .layout_no_wrap(sync_text.clone(), FontId::proportional(11.0), p.accent)
                                            .size()
                                            .x
                                    };
                                    let pin_w = if pinned { 16.0 } else { 0.0 };
                                    let dirty_w = if dirty { 12.0 } else { 0.0 };
                                    let close_w = if can_close_tab { 22.0 } else { 0.0 };
                                    let min_w = if pinned { 64.0 } else { 88.0 };
                                    let w = (12.0 + pin_w + title_g.size().x + dirty_w + sync_w + close_w + 10.0)
                                        .max(min_w);

                                    let (rect, resp) =
                                        ui.allocate_exact_size(vec2(w, tab_h), Sense::click_and_drag());

                                    if is_active && scroll_to_active {
                                        resp.scroll_to_me(Some(Align::Center));
                                    }

                                    let bg = if is_active {
                                        p.bg
                                    } else if resp.hovered() && self.tab_drag.is_none() {
                                        p.hover
                                    } else if pinned {
                                        p.panel_bg.gamma_multiply(0.55)
                                    } else {
                                        Color32::TRANSPARENT
                                    };
                                    let rounding = CornerRadius {
                                        nw: 6,
                                        ne: 6,
                                        sw: 0,
                                        se: 0,
                                    };
                                    ui.painter().rect_filled(rect, rounding, bg);
                                    if is_active {
                                        ui.painter().hline(
                                            rect.x_range(),
                                            rect.bottom() - 1.0,
                                            Stroke::new(2.0, p.accent),
                                        );
                                    }

                                    let mut x = rect.left() + 12.0;
                                    let cy = rect.center().y;

                                    if pinned {
                                        let pin_col = if is_active { p.accent } else { p.text_dim };
                                        paint_pin_icon(ui.painter(), pos2(x + 4.0, cy), pin_col);
                                        x += 16.0;
                                    }

                                    ui.painter().galley(
                                        pos2(x, cy - title_g.size().y * 0.5),
                                        title_g.clone(),
                                        Color32::TRANSPARENT,
                                    );
                                    x += title_g.size().x;

                                    if dirty {
                                        ui.painter().circle_filled(pos2(x + 7.0, cy), 3.5, p.modified);
                                        x += 12.0;
                                    }
                                    if !sync_text.is_empty() {
                                        let sg = ui.painter().layout_no_wrap(
                                            sync_text.clone(),
                                            FontId::proportional(11.0),
                                            p.accent,
                                        );
                                        ui.painter().galley(
                                            pos2(x + 2.0, cy - sg.size().y * 0.5),
                                            sg,
                                            Color32::TRANSPARENT,
                                        );
                                    }

                                    let mut close_clicked = false;
                                    if can_close_tab && (is_active || resp.hovered()) && self.tab_drag.is_none() {
                                        let close_rect = Rect::from_center_size(
                                            pos2(rect.right() - 13.0, cy),
                                            vec2(16.0, 16.0),
                                        );
                                        let close_resp = ui.interact(
                                            close_rect,
                                            ui.scope_id().with(("tab-close", path)),
                                            Sense::click(),
                                        );
                                        let col = if close_resp.hovered() { p.text } else { p.text_dim };
                                        if close_resp.hovered() {
                                            ui.painter().rect_filled(close_rect, 4.0, p.hover);
                                        }
                                        ui.painter().text(
                                            close_rect.center(),
                                            egui::Align2::CENTER_CENTER,
                                            "×",
                                            FontId::proportional(14.0),
                                            col,
                                        );
                                        if close_resp.clicked() {
                                            close_clicked = true;
                                            action = Some(TabAction::Close(path.clone()));
                                        }
                                    }

                                    if !close_clicked {
                                        if resp.drag_started() {
                                            self.tab_drag = Some(path.clone());
                                        } else if resp.middle_clicked() && can_close_tab {
                                            action = Some(TabAction::Close(path.clone()));
                                        } else if resp.clicked() && !is_active {
                                            action = Some(TabAction::Select(path.clone()));
                                        }
                                    }

                                    // Context menu for tab operations.
                                    let has_other_unpinned = self
                                        .open_tabs
                                        .iter()
                                        .any(|t| !t.pinned && &t.path != path);
                                    let has_unpinned_left = self.open_tabs[..idx].iter().any(|t| !t.pinned);
                                    let has_unpinned_right = self.open_tabs[idx + 1..].iter().any(|t| !t.pinned);
                                    let has_closable_unpinned = if pinned_count > 0 {
                                        self.open_tabs.iter().any(|t| !t.pinned)
                                    } else {
                                        total_tabs > 1
                                    };
                                    let (group_start, group_end) = if pinned {
                                        (0, pinned_count)
                                    } else {
                                        (pinned_count, total_tabs)
                                    };
                                    let can_move_left = idx > group_start;
                                    let can_move_right = idx + 1 < group_end;

                                    resp.context_menu(|ui| {
                                        ui.set_min_width(190.0);
                                        let pin_label = if pinned { "Unpin Tab" } else { "Pin Tab" };
                                        if ui.button(pin_label).clicked() {
                                            action = Some(TabAction::TogglePin(path.clone()));
                                            ui.close();
                                        }
                                        ui.separator();
                                        if ui
                                            .add_enabled(can_close_tab, egui::Button::new("Close"))
                                            .clicked()
                                        {
                                            action = Some(TabAction::Close(path.clone()));
                                            ui.close();
                                        }
                                        if ui
                                            .add_enabled(has_other_unpinned, egui::Button::new("Close Others"))
                                            .clicked()
                                        {
                                            action = Some(TabAction::CloseOthers(path.clone()));
                                            ui.close();
                                        }
                                        if ui
                                            .add_enabled(has_unpinned_left, egui::Button::new("Close to the Left"))
                                            .clicked()
                                        {
                                            action = Some(TabAction::CloseLeft(path.clone()));
                                            ui.close();
                                        }
                                        if ui
                                            .add_enabled(has_unpinned_right, egui::Button::new("Close to the Right"))
                                            .clicked()
                                        {
                                            action = Some(TabAction::CloseRight(path.clone()));
                                            ui.close();
                                        }
                                        if ui
                                            .add_enabled(
                                                has_closable_unpinned,
                                                egui::Button::new("Close All Unpinned"),
                                            )
                                            .clicked()
                                        {
                                            action = Some(TabAction::CloseUnpinned);
                                            ui.close();
                                        }
                                        ui.separator();
                                        let reopen_label = match &last_closed {
                                            Some(closed_p) => format!("Reopen {}", repo_name(closed_p)),
                                            None => "Reopen Closed Tab".to_string(),
                                        };
                                        if ui
                                            .add_enabled(last_closed.is_some(), egui::Button::new(reopen_label))
                                            .clicked()
                                        {
                                            action = Some(TabAction::ReopenClosed);
                                            ui.close();
                                        }
                                        ui.separator();
                                        if ui
                                            .add_enabled(can_move_left, egui::Button::new("Move Left"))
                                            .clicked()
                                        {
                                            action = Some(TabAction::MoveBy(path.clone(), -1));
                                            ui.close();
                                        }
                                        if ui
                                            .add_enabled(can_move_right, egui::Button::new("Move Right"))
                                            .clicked()
                                        {
                                            action = Some(TabAction::MoveBy(path.clone(), 1));
                                            ui.close();
                                        }
                                        ui.separator();
                                        if ui.button("Copy Repository Path").clicked() {
                                            action = Some(TabAction::CopyPath(path.clone()));
                                            ui.close();
                                        }
                                    });

                                    let cursor = if self.tab_drag.is_some() {
                                        CursorIcon::Grabbing
                                    } else {
                                        CursorIcon::PointingHand
                                    };
                                    let resp = resp.on_hover_cursor(cursor);
                                    if self.tab_drag.is_none() {
                                        resp.on_hover_ui(|ui| {
                                            let header = if pinned {
                                                format!("{name}  (Pinned)")
                                            } else {
                                                name.clone()
                                            };
                                            ui.label(egui::RichText::new(header).strong());
                                            ui.label(
                                                egui::RichText::new(path.display().to_string())
                                                    .small()
                                                    .color(p.text_dim),
                                            );
                                            if let Some(branch) = &branch_name {
                                                let mut info = format!("Branch: {branch}");
                                                if change_count > 0 {
                                                    info.push_str(&format!("  •  {change_count} changed"));
                                                }
                                                if !sync_text.is_empty() {
                                                    info.push_str(&format!("  • {sync_text}"));
                                                }
                                                ui.label(egui::RichText::new(info).small().color(p.accent));
                                            }
                                        });
                                    }

                                    rendered.push(RenderedTab {
                                        idx,
                                        path: path.clone(),
                                        pinned,
                                        rect,
                                    });
                                }
                            });
                        });
                    tab_bar_rect = scroll_out.inner_rect;
                },
            );

            // Far-right tab list dropdown button for quick jumping when many tabs are open.
            ui.add_space(2.0);
            let list_resp = ui
                .add_sized(
                    vec2(26.0, 26.0),
                    egui::Button::new(egui::RichText::new("▾").size(13.0).color(p.text_dim))
                        .fill(Color32::TRANSPARENT)
                        .stroke(Stroke::NONE)
                        .corner_radius(4.0),
                )
                .on_hover_cursor(CursorIcon::PointingHand)
                .on_hover_text("Open tabs");

            egui::Popup::menu(&list_resp).show(|ui| {
                ui.set_min_width(210.0);
                for tab in &self.open_tabs {
                    let is_active = selected.as_ref() == Some(&tab.path);
                    let name = repo_name(&tab.path);
                    let dirty = self
                        .repos
                        .get(&tab.path)
                        .and_then(|s| s.status.as_ref())
                        .is_some_and(|st| st.change_count() > 0);
                    let prefix = if is_active {
                        "● "
                    } else if tab.pinned {
                        "◆ "
                    } else {
                        "   "
                    };
                    let suffix = if dirty { " •" } else { "" };
                    let label = format!("{prefix}{name}{suffix}");
                    let rt = if is_active {
                        egui::RichText::new(label).strong().color(p.accent)
                    } else {
                        egui::RichText::new(label)
                    };
                    if ui.button(rt).clicked() {
                        action = Some(TabAction::Select(tab.path.clone()));
                        ui.close();
                    }
                }
                if last_closed.is_some() || total_tabs > 1 {
                    ui.separator();
                }
                if let Some(closed_p) = &last_closed {
                    if ui
                        .button(format!("Reopen {}", repo_name(closed_p)))
                        .clicked()
                    {
                        action = Some(TabAction::ReopenClosed);
                        ui.close();
                    }
                }
                let has_closable = if pinned_count > 0 {
                    self.open_tabs.iter().any(|t| !t.pinned)
                } else {
                    total_tabs > 1
                };
                if has_closable && ui.button("Close All Unpinned").clicked() {
                    action = Some(TabAction::CloseUnpinned);
                    ui.close();
                }
            });
        });

        // Handle active drag-and-drop reordering & visual drop indicator.
        if let Some(drag_path) = self.tab_drag.clone() {
            let drag_pinned = self.is_tab_pinned(&drag_path);
            let group_tabs: Vec<&RenderedTab> = rendered
                .iter()
                .filter(|t| t.pinned == drag_pinned)
                .collect();

            let pointer_pos = ctx.pointer_interact_pos();
            let mut insert_idx = self.tab_index(&drag_path).unwrap_or(0);
            let mut indicator_x: Option<f32> = None;

            if let (Some(pos), false) = (pointer_pos, group_tabs.is_empty()) {
                let mut found = false;
                for t in &group_tabs {
                    if pos.x < t.rect.center().x {
                        insert_idx = t.idx;
                        indicator_x = Some(t.rect.left() - 1.0);
                        found = true;
                        break;
                    }
                }
                if !found {
                    if let Some(last) = group_tabs.last() {
                        insert_idx = last.idx + 1;
                        indicator_x = Some(last.rect.right() + 1.0);
                    }
                }
            }

            if ctx.input(|i| i.pointer.any_down()) {
                ctx.set_cursor_icon(CursorIcon::Grabbing);
                if let Some(ix) = indicator_x {
                    let top = tab_bar_rect.top() + 2.0;
                    let bot = tab_bar_rect.bottom() - 2.0;
                    let painter = ctx.layer_painter(egui::LayerId::new(
                        Order::Foreground,
                        egui::Id::unique("tab-drop-indicator"),
                    ));
                    painter.vline(ix, top..=bot, Stroke::new(2.0, p.accent));
                    painter.circle_filled(pos2(ix, top), 2.5, p.accent);
                    painter.circle_filled(pos2(ix, bot), 2.5, p.accent);
                }
                if let Some(pos) = pointer_pos {
                    let label = repo_name(&drag_path);
                    egui::Area::new(egui::Id::unique("tab-drag-ghost"))
                        .order(Order::Tooltip)
                        .interactable(false)
                        .fixed_pos(pos + vec2(12.0, 10.0))
                        .show(&ctx, |ui| {
                            egui::Frame::NONE
                                .fill(p.panel_bg)
                                .stroke(Stroke::new(1.0, p.accent))
                                .corner_radius(5.0)
                                .inner_margin(egui::Margin::symmetric(10, 4))
                                .show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        if drag_pinned {
                                            let (r, _) = ui.allocate_exact_size(vec2(10.0, 12.0), Sense::hover());
                                            paint_pin_icon(ui.painter(), r.center(), p.accent);
                                        }
                                        ui.label(egui::RichText::new(label).strong().size(12.0).color(p.text));
                                    });
                                });
                        });
                }
            } else {
                self.move_tab(&drag_path, insert_idx);
                self.tab_drag = None;
            }
        }

        if let Some(act) = action {
            match act {
                TabAction::Select(path) => self.select(&ctx, path),
                TabAction::Close(path) => self.close_tab(&ctx, &path),
                TabAction::TogglePin(path) => self.toggle_pin_tab(&path),
                TabAction::CloseOthers(path) => self.close_other_tabs(&ctx, &path),
                TabAction::CloseLeft(path) => self.close_tabs_to_left(&ctx, &path),
                TabAction::CloseRight(path) => self.close_tabs_to_right(&ctx, &path),
                TabAction::CloseUnpinned => self.close_unpinned_tabs(&ctx),
                TabAction::ReopenClosed => self.reopen_closed_tab(&ctx),
                TabAction::MoveBy(path, delta) => self.move_tab_by(&path, delta),
                TabAction::CopyPath(path) => ctx.copy_text(path.display().to_string()),
            }
        }
    }
}

/// Draw a crisp small pushpin vector icon centered at `c`.
fn paint_pin_icon(painter: &egui::Painter, c: egui::Pos2, color: Color32) {
    // Angled pushpin head + stem + needle
    painter.line_segment(
        [pos2(c.x - 1.5, c.y - 3.5), pos2(c.x + 2.5, c.y - 3.5)],
        Stroke::new(1.5, color),
    );
    painter.line_segment(
        [pos2(c.x + 0.5, c.y - 3.5), pos2(c.x + 0.5, c.y + 0.5)],
        Stroke::new(1.3, color),
    );
    painter.line_segment(
        [pos2(c.x - 2.5, c.y + 0.5), pos2(c.x + 3.5, c.y + 0.5)],
        Stroke::new(1.5, color),
    );
    painter.line_segment(
        [pos2(c.x + 0.5, c.y + 0.5), pos2(c.x + 0.5, c.y + 4.0)],
        Stroke::new(1.2, color),
    );
}
