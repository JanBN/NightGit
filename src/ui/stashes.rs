//! Stash page: the list on the left, the files of the selected stash on the right.
use crate::ui::widgets::Pointer as _;
use crate::theme::{Radius, Space, TextSize};
use crate::app::App;
use crate::git::{self, Stash};
use crate::model::{ChangeKind, FileChange};
use crate::theme::Palette;
use crate::ui::dialogs::Dialog;
use crate::ui::fonts::semibold;
use crate::ui::jobs::{Data, Op};
use crate::ui::nav::{OverlayKind, Page, Slot, slot_content};
use crate::ui::toasts::ToastKind;
use crate::ui::widgets::{self, Icon};
use egui::{Align2, FontId, Rect, RichText, Sense, pos2, vec2};
use std::path::PathBuf;

const ROW: f32 = 46.0;
const FILE_ROW: f32 = 25.0;
const SCM_HEADER: f32 = 24.0;
const SCM_ROW: f32 = 26.0;

#[derive(Clone, Copy)]
enum Action {
    Apply,
    Pop,
    Branch,
    Rename,
    Drop,
}

impl App {
    /// Keep a valid selection after the list was re-read.
    pub(crate) fn keep_stash_selection(&mut self) {
        let list = self.view.stash_list.items();
        let selected = self.view.stash_selected.as_ref();
        let keep = list.is_some_and(|l| l.iter().any(|s| Some(&s.hash) == selected));
        if !keep {
            match list.and_then(|l| l.first()).map(|s| s.hash.clone()) {
                Some(hash) => self.select_stash(hash),
                None => {
                    self.view.stash_selected = None;
                    self.view.stash_files = Slot::default();
                }
            }
        }
    }

    pub(crate) fn select_stash(&mut self, hash: String) {
        let Some(repo) = self.selected().cloned() else {
            return;
        };
        self.view.stash_selected = Some(hash.clone());
        self.view.stash_files = Slot::default();
        let id = self.id();
        self.view.stash_files.start(id);
        self.jobs.load(id, move || Data::StashFiles(git::stash_files(&repo, &hash)));
    }

    /// Dialog with the options of "git stash push".
    pub(crate) fn new_stash(&mut self) {
        let Some(repo) = self.selected().cloned() else {
            return;
        };
        let Some(status) = self.selected_status() else {
            return;
        };
        let mut files: Vec<FileChange> = status.staged.clone();
        for change in &status.unstaged {
            if !files.iter().any(|f| f.path == change.path) {
                files.push(change.clone());
            }
        }
        if files.is_empty() {
            self.toasts.push(ToastKind::Info, "Nothing to stash", "");
            return;
        }
        files.sort_by(|a, b| a.path.cmp(&b.path));
        let untracked = files.iter().any(|f| f.kind == ChangeKind::Untracked);
        self.dialog = Some(Dialog::StashSave {
            repo,
            message: String::new(),
            untracked,
            keep_index: false,
            files: files.into_iter().map(|f| (f, true)).collect(),
        });
    }

    pub(crate) fn stashes_ui(&mut self, ui: &mut egui::Ui) {
        let p = Palette::of(ui);
        let Some(repo) = self.selected().cloned() else {
            return;
        };
        let mut save = false;
        let dirty = self.selected_status().is_some_and(|s| s.change_count() > 0);
        let loading = self.view.stash_list.loading;
        widgets::page_header(ui, "Stashes", loading, |ui| {
            save = ui.add_enabled(dirty, egui::Button::new("Stash changes…")).clicked();
        });
        if save {
            self.new_stash();
        }

        let Some(list) = slot_content(ui, &self.view.stash_list) else {
            return;
        };
        if list.is_empty() {
            widgets::empty_state(ui, "No stashes", "Stashed work in progress shows up here.");
            return;
        }
        let selected = self.view.stash_selected.clone();
        let idle = self.repos.get(&repo).is_some_and(|s| s.task.is_none());
        let opened = match self.active_overlay_kind() {
            Some(OverlayKind::CommitFile { path, .. }) => Some(path.clone()),
            _ => None,
        };

        let rename_key = idle && rename_key_pressed(ui, self.dialog.is_some());
        let mut pick = None;
        let mut action: Option<(Action, Stash)> = None;
        let mut open: Option<(Vec<crate::model::FileChange>, usize, String, bool)> = None;
        let mut reveal: Option<String> = None;
        let height = ui.available_height();
        let avail_w = ui.available_width();
        let splitter_w = 8.0;
        let min_left = 200.0_f32;
        let min_right = 220.0_f32;
        let max_left =
            (avail_w - splitter_w - 2.0 * ui.spacing().item_spacing.x - min_right).max(min_left);
        let default_width = (avail_w * 0.45).clamp(260.0, 520.0);
        let width = self.stash_split_width.unwrap_or(default_width).clamp(min_left, max_left);
        let mut next_split = self.stash_split_width;
        ui.horizontal_top(|ui| {
            ui.allocate_ui_with_layout(
                vec2(width, height),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    ui.set_min_size(vec2(width, height));
                    ui.spacing_mut().item_spacing.y = 0.0;
                    egui::ScrollArea::vertical()
                        .id_salt("stash-list")
                        .auto_shrink([false, false])
                        .show_rows(ui, ROW, list.len(), |ui, range| {
                            for s in &list[range] {
                                let is_selected = selected.as_ref() == Some(&s.hash);
                                let (rect, response) = widgets::list_row(ui, ROW, is_selected);
                                let response = response.pointer();
                                widgets::text_line(
                                    ui.painter(),
                                    pos2(rect.left() + 10.0, rect.top() + 15.0),
                                    rect.width() - 20.0,
                                    &[(&s.message, semibold(TextSize::MD), p.text)],
                                );
                                let meta = format!(
                                    "stash@{{{}}}  ·  {}  ·  {}",
                                    s.index,
                                    s.branch.as_deref().unwrap_or("detached"),
                                    s.date
                                );
                                widgets::text_line(
                                    ui.painter(),
                                    pos2(rect.left() + 10.0, rect.bottom() - 14.0),
                                    rect.width() - 20.0,
                                    &[(&meta, FontId::proportional(TextSize::SM), p.text_dim)],
                                );
                                if response.clicked() || response.secondary_clicked() {
                                    pick = Some(s.hash.clone());
                                }
                                if rename_key && response.hovered() {
                                    action = Some((Action::Rename, s.clone()));
                                }
                                response.context_menu(|ui| {
                                    stash_context_menu(ui, idle, s, &mut action);
                                });
                            }
                        });
                },
            );
            let (split_rect, split_resp) =
                ui.allocate_exact_size(vec2(splitter_w, height), Sense::click_and_drag());
            let active = split_resp.hovered() || split_resp.dragged();
            if active {
                ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
            }
            let stroke = if active {
                egui::Stroke::new(2.0, p.accent)
            } else {
                egui::Stroke::new(1.0, p.border)
            };
            ui.painter().vline(split_rect.center().x, split_rect.y_range(), stroke);
            if split_resp.double_clicked() {
                next_split = None;
            } else {
                let dx = split_resp.drag_delta().x;
                if dx != 0.0 {
                    next_split = Some((width + dx).clamp(min_left, max_left));
                }
            }
            ui.vertical(|ui| {
                let Some(stash) = list.iter().find(|s| selected.as_ref() == Some(&s.hash)) else {
                    return;
                };
                ui.horizontal_wrapped(|ui| {
                    ui.add_enabled_ui(idle, |ui| {
                        if widgets::primary_button(ui, "Apply", 72.0)
                            .on_hover_text("Restore the changes and keep the stash")
                            .clicked()
                        {
                            action = Some((Action::Apply, stash.clone()));
                        }
                        if ui
                            .button("Pop")
                            .on_hover_text("Restore the changes and remove the stash")
                            .clicked()
                        {
                            action = Some((Action::Pop, stash.clone()));
                        }
                        if ui.button("Branch…").clicked() {
                            action = Some((Action::Branch, stash.clone()));
                        }
                        if ui.button(RichText::new("Drop…").color(p.deleted)).clicked() {
                            action = Some((Action::Drop, stash.clone()));
                        }
                    });
                });
                ui.add_space(Space::XS);
                let Some(files) = slot_content(ui, &self.view.stash_files) else {
                    return;
                };
                ui.label(
                    RichText::new(format!("{} file(s)", files.len()))
                        .font(semibold(TextSize::SM))
                        .color(p.text_dim),
                );
                ui.spacing_mut().item_spacing.y = 0.0;
                egui::ScrollArea::vertical()
                    .id_salt(("stash-files", &stash.hash))
                    .auto_shrink([false, false])
                    .show_rows(ui, FILE_ROW, files.len(), |ui, range| {
                        for row_idx in range {
                            let file = &files[row_idx];
                            let (rect, response) = ui.allocate_exact_size(
                                vec2(ui.available_width(), FILE_ROW),
                                Sense::click(),
                            );
                            let response = response.pointer();
                            if opened.as_ref() == Some(&file.path) {
                                ui.painter().rect_filled(rect, Radius::MD, p.selected);
                            } else if response.hovered() {
                                ui.painter().rect_filled(rect, Radius::MD, p.hover);
                            }
                            widgets::file_row(ui, rect, file, 0.0);
                            let response = response.on_hover_text(format!(
                                "{}\nCtrl+Click or Middle-click to open in new tab",
                                file.path
                            ));
                            let cmd = ui.input(|i| i.modifiers.command);
                            if response.middle_clicked() {
                                open = Some((files.clone(), row_idx, stash.hash.clone(), true));
                            } else if response.clicked() {
                                open = Some((files.clone(), row_idx, stash.hash.clone(), cmd));
                            }
                            response.context_menu(|ui| {
                                if ui.button("Open diff").clicked() {
                                    open = Some((files.clone(), row_idx, stash.hash.clone(), false));
                                    ui.close();
                                }
                                if ui.button("Open diff in new tab").clicked() {
                                    open = Some((files.clone(), row_idx, stash.hash.clone(), true));
                                    ui.close();
                                }
                                ui.separator();
                                if ui.button("Copy path").clicked() {
                                    ui.ctx().copy_text(file.path.clone());
                                    ui.close();
                                }
                                if ui.button("Reveal in File Explorer").clicked() {
                                    reveal = Some(file.path.clone());
                                    ui.close();
                                }
                            });
                        }
                    });
            });
        });
        self.stash_split_width = next_split;
        if rename_key
            && action.is_none()
            && let Some(s) = list.iter().find(|s| selected.as_ref() == Some(&s.hash))
        {
            action = Some((Action::Rename, s.clone()));
        }

        if let Some(hash) = pick
            && selected.as_ref() != Some(&hash)
        {
            self.select_stash(hash);
        }
        if let Some((files, index, hash, force_new_tab)) = open {
            self.open_readonly_in_list_in_tab(files, index, hash, force_new_tab);
        }
        if let Some(path) = reveal {
            self.jobs.reveal_in_explorer(repo.join(path));
        }
        if let Some((what, s)) = action {
            self.run_stash_action(repo, what, s);
        }
    }

    fn run_stash_action(&mut self, repo: PathBuf, what: Action, s: Stash) {
        let (index, hash) = (s.index, s.hash);
        match what {
            Action::Apply => self.run_op(repo, Op::StashApply { index, hash }),
            Action::Pop => self.run_op(repo, Op::StashPopAt { index, hash }),
            Action::Rename => {
                self.dialog = Some(Dialog::StashRename {
                    repo,
                    index,
                    hash,
                    message: s.message.clone(),
                    old: s.message,
                })
            }
            Action::Branch => {
                self.dialog = Some(Dialog::StashBranch { repo, index, hash, name: String::new() })
            }
            Action::Drop => {
                let text = format!("Drop stash@{{{index}}}: {}?", s.message);
                let mut dialog = Dialog::confirm(repo, Op::StashDrop { index, hash });
                dialog.set_text(text);
                self.dialog = Some(dialog);
            }
        }
    }

    /// Height reserved for the collapsible Stashes section in the Source Control sidebar.
    pub(crate) fn scm_stashes_height(&self, avail_h: f32) -> f32 {
        let count = self.view.stash_list.items().map_or(0, Vec::len);
        if self.view.stashes_collapsed || count == 0 {
            return SCM_HEADER;
        }
        let needed = SCM_HEADER + count as f32 * SCM_ROW;
        let cap = (avail_h * 0.4).clamp(110.0, 220.0);
        needed.min(cap)
    }

    /// Collapsible Stashes section at the bottom of the Source Control sidebar.
    pub(crate) fn scm_stashes_ui(&mut self, ui: &mut egui::Ui, repo: &PathBuf) {
        let p = Palette::of(ui);
        let idle = self.repos.get(repo).is_some_and(|s| s.task.is_none());
        let dirty = self.selected_status().is_some_and(|s| s.change_count() > 0);
        let list = self.view.stash_list.items().cloned().unwrap_or_default();
        let collapsed = self.view.stashes_collapsed || list.is_empty();
        let selected = self.view.stash_selected.clone();

        ui.spacing_mut().item_spacing.y = 0.0;

        // Section header matching Source Control's Staged/Changes headers.
        let (rect, response) =
            ui.allocate_exact_size(vec2(ui.available_width(), SCM_HEADER), Sense::click());
        let response = if !list.is_empty() { response.pointer() } else { response };
        let hovered = ui.rect_contains_pointer(rect);
        let y = rect.center().y;
        let indent = rect.left() + 4.0;
        if hovered {
            ui.painter().rect_filled(rect, Radius::MD, p.hover);
        }
        let chev = Rect::from_center_size(pos2(indent + 6.0, y), vec2(12.0, 12.0));
        let icon = if collapsed { Icon::ChevronRight } else { Icon::ChevronDown };
        widgets::paint_icon(ui.painter(), chev, icon, p.text_dim);

        let drawn = ui.painter().text(
            pos2(indent + 16.0, y),
            Align2::LEFT_CENTER,
            "Stashes",
            semibold(TextSize::SM),
            p.text,
        );
        let count = list.len().to_string();
        widgets::badge(
            ui.painter(),
            drawn.right() + 14.0 + 7.0 * count.len() as f32,
            y,
            &count,
            p.border,
            p.text_dim,
        );

        let add_rect = Rect::from_center_size(pos2(rect.right() - 12.0, y), vec2(22.0, 22.0));
        let add_id = ui.scope_id().with("scm-stash-add");
        let add_clicked = ui
            .add_enabled_ui(idle && dirty, |ui| {
                widgets::icon_button_at(ui, add_rect, add_id, Icon::Plus, "Stash changes…").clicked()
            })
            .inner;

        if response.clicked() && !list.is_empty() {
            self.view.stashes_collapsed = !self.view.stashes_collapsed;
        }
        if add_clicked {
            self.new_stash();
        }
        if collapsed {
            return;
        }

        let rename_key = idle && rename_key_pressed(ui, self.dialog.is_some());
        let mut pick = None;
        let mut action: Option<(Action, Stash)> = None;
        egui::ScrollArea::vertical()
            .id_salt("scm-stashes")
            .auto_shrink([false, false])
            .show_rows(ui, SCM_ROW, list.len(), |ui, range| {
                for s in &list[range] {
                    let (rect, response) =
                        ui.allocate_exact_size(vec2(ui.available_width(), SCM_ROW), Sense::click());
                    let response = response.pointer();
                    let is_selected =
                        self.page == Page::Stashes && selected.as_ref() == Some(&s.hash);
                    if is_selected {
                        ui.painter().rect_filled(rect, Radius::MD, p.selected);
                    } else if response.hovered() {
                        ui.painter().rect_filled(rect, Radius::MD, p.hover);
                    }

                    let y = rect.center().y;
                    let icon_rect =
                        Rect::from_center_size(pos2(rect.left() + 14.0, y), vec2(14.0, 14.0));
                    widgets::paint_icon(ui.painter(), icon_rect, Icon::Stash, p.text_dim);

                    let idx = format!("stash@{{{}}}", s.index);
                    let idx_w = 56.0;
                    let msg_x = rect.left() + 26.0;
                    let msg_w = (rect.right() - msg_x - idx_w - 8.0).max(40.0);
                    widgets::text_line(
                        ui.painter(),
                        pos2(msg_x, y),
                        msg_w,
                        &[(&s.message, FontId::proportional(TextSize::SM), p.text)],
                    );
                    ui.painter().text(
                        pos2(rect.right() - 8.0, y),
                        Align2::RIGHT_CENTER,
                        &idx,
                        FontId::proportional(TextSize::XS),
                        p.text_dim,
                    );

                    let tip = format!(
                        "{}\n{} · {} · {}\nClick to inspect · Right-click for actions",
                        s.message,
                        idx,
                        s.branch.as_deref().unwrap_or("detached"),
                        s.date
                    );
                    let response = response.on_hover_text(tip);
                    if response.clicked() {
                        pick = Some(s.hash.clone());
                    }
                    if rename_key && response.hovered() {
                        action = Some((Action::Rename, s.clone()));
                    }
                    response.context_menu(|ui| {
                        stash_context_menu(ui, idle, s, &mut action);
                    });
                }
            });

        if let Some(hash) = pick {
            self.select_stash(hash);
            if self.page != Page::Stashes {
                self.go(Page::Stashes);
            }
        }
        if let Some((what, s)) = action {
            self.run_stash_action(repo.clone(), what, s);
        }
    }
}

/// F2 pressed while no dialog or text field wants the key.
fn rename_key_pressed(ui: &egui::Ui, dialog_open: bool) -> bool {
    !dialog_open
        && !ui.ctx().egui_wants_keyboard_input()
        && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::F2))
}

fn stash_context_menu(
    ui: &mut egui::Ui,
    idle: bool,
    s: &Stash,
    action: &mut Option<(Action, Stash)>,
) {
    for (what, label) in [
        (Action::Apply, "Apply"),
        (Action::Pop, "Pop"),
        (Action::Branch, "Create branch from stash…"),
        (Action::Rename, "Rename…  (F2)"),
        (Action::Drop, "Drop…"),
    ] {
        if ui.add_enabled(idle, egui::Button::new(label)).clicked() {
            *action = Some((what, s.clone()));
            ui.close();
        }
    }
}
