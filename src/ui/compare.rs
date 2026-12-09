//! Compare two refs: commits on either side, changed files, and inline/full-screen diff.
use crate::ui::widgets::Pointer as _;
use crate::theme::{Radius, Space, TextSize};
use crate::app::App;
use crate::git::{self, Comparison};
use crate::model::{Commit, FileChange};
use crate::theme::Palette;
use crate::ui::features::{DiffTool, Feature, FeatureEvent};
use crate::ui::fonts::semibold;
use crate::ui::jobs::{Data, short};
use crate::ui::nav::{OverlayKind, Page, Slot, slot_content};
use crate::ui::toasts::ToastKind;
use crate::ui::widgets;
use egui::{FontId, RichText, Sense, Stroke, pos2, vec2};
use std::path::PathBuf;

const COMMIT_ROW: f32 = 40.0;
const FILE_ROW: f32 = 25.0;
const SPLITTER_W: f32 = 8.0;

pub struct CompareState {
    pub left: String,
    pub right: String,
    pub left_query: String,
    pub right_query: String,
    pub merge_base: bool,
    pub result: Slot<Comparison>,
    pub selected_commit: Option<String>,
    pub commit_files: Slot<Vec<FileChange>>,
    pub selected_file: Option<String>,
    pub diff: Option<DiffTool>,
    pub repo: Option<PathBuf>,
    pub commits_split_width: Option<f32>,
    pub files_split_width: Option<f32>,
}

impl Default for CompareState {
    fn default() -> Self {
        CompareState {
            left: String::new(),
            right: String::new(),
            left_query: String::new(),
            right_query: String::new(),
            merge_base: true,
            result: Slot::default(),
            selected_commit: None,
            commit_files: Slot::default(),
            selected_file: None,
            diff: None,
            repo: None,
            commits_split_width: None,
            files_split_width: None,
        }
    }
}

impl CompareState {
    pub fn reset_selection(&mut self) {
        self.selected_commit = None;
        self.commit_files = Slot::default();
        self.selected_file = None;
        self.diff = None;
    }

    pub fn on_comparison_loaded(&mut self, ctx: &egui::Context) {
        if self.selected_commit.is_some() {
            return;
        }
        let Some(comp) = self.result.items() else {
            self.selected_file = None;
            self.diff = None;
            return;
        };
        let keep = self
            .selected_file
            .as_deref()
            .and_then(|p| comp.files.iter().find(|f| f.path == p))
            .cloned()
            .or_else(|| comp.files.first().cloned());
        match keep {
            Some(file) => {
                let base = comp
                    .merge_base
                    .clone()
                    .filter(|_| self.merge_base)
                    .unwrap_or_else(|| self.left.clone());
                let source = git::DiffSource::Range(base, self.right.clone());
                self.set_diff(file, source, ctx);
            }
            None => {
                self.selected_file = None;
                self.diff = None;
            }
        }
    }

    pub fn on_commit_files_loaded(&mut self, ctx: &egui::Context) {
        let Some(hash) = self.selected_commit.clone() else {
            return;
        };
        let Some(files) = self.commit_files.items() else {
            self.selected_file = None;
            self.diff = None;
            return;
        };
        let keep = self
            .selected_file
            .as_deref()
            .and_then(|p| files.iter().find(|f| f.path == p))
            .cloned()
            .or_else(|| files.first().cloned());
        match keep {
            Some(file) => self.set_diff(file, git::DiffSource::Commit(hash), ctx),
            None => {
                self.selected_file = None;
                self.diff = None;
            }
        }
    }

    fn set_diff(&mut self, file: FileChange, source: git::DiffSource, ctx: &egui::Context) {
        self.selected_file = Some(file.path.clone());
        if let Some(repo) = self.repo.clone() {
            self.diff = Some(DiffTool::readonly(repo, file, source, ctx).embedded());
        }
    }
}

fn ref_picker(
    ui: &mut egui::Ui,
    salt: &str,
    value: &mut String,
    query: &mut String,
    refs: &[(&str, bool)],
) -> bool {
    let p = Palette::of(ui);
    let mut changed = false;
    let display = if value.is_empty() {
        "Choose…".to_owned()
    } else {
        short(value).to_string()
    };
    let text = widgets::elided(176.0, &[(&display, FontId::proportional(TextSize::MD), p.text)]);
    let btn = widgets::picker_button(ui, text, 210.0)
        .on_hover_text(if value.is_empty() { "Choose a branch" } else { value.as_str() });
    let just_opened = btn.clicked();
    if just_opened {
        query.clear();
    }

    egui::Popup::menu(&btn)
        .id(egui::Id::unique(salt))
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| {
            ui.set_width(340.0);
            let edit = ui.add(
                egui::TextEdit::singleline(query)
                    .hint_text("Type to filter branches…")
                    .desired_width(f32::INFINITY)
                    .margin(egui::Margin::symmetric(8, 5)),
            );
            crate::ui::widgets::active_filter_border(ui, &edit, !query.trim().is_empty());
            if just_opened {
                edit.request_focus();
            }
            let needle = query.trim().to_lowercase();
            let mut matches: Vec<(&str, bool)> = std::iter::once(("HEAD", false))
                .chain(refs.iter().copied())
                .filter(|(name, _)| needle.is_empty() || name.to_lowercase().contains(&needle))
                .collect();
            // Keep "HEAD" first only when no filter, or sort favorites before non-favorites.
            matches.sort_by_key(|&(name, fav)| (!fav, name != "HEAD"));

            let enter = edit.has_focus()
                && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter));
            if enter && let Some(&(first, _)) = matches.first() {
                *value = first.to_owned();
                changed = true;
                ui.close();
            }

            ui.add_space(Space::XS);
            egui::ScrollArea::vertical()
                .id_salt((salt, "scroll"))
                .max_height(340.0)
                .auto_shrink([false, false])
                .show_rows(ui, 24.0, matches.len(), |ui, range| {
                    for &(name, fav) in &matches[range] {
                        let selected = *value == name;
                        let label = if fav { format!("★ {name}") } else { name.to_owned() };
                        if ui.selectable_label(selected, label).clicked() {
                            *value = name.to_owned();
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

#[derive(Clone, Copy)]
enum CommitAction {
    ToggleSelect,
    CopyHash,
}

fn commit_row(ui: &mut egui::Ui, c: &Commit, selected: bool) -> Option<CommitAction> {
    let p = Palette::of(ui);
    let (rect, response) = widgets::list_row(ui, COMMIT_ROW, selected);
    let response = response.pointer();
    let width = rect.width() - 20.0;
    widgets::text_line(
        ui.painter(),
        pos2(rect.left() + 10.0, rect.top() + 12.0),
        width,
        &[(&c.subject, FontId::proportional(TextSize::MD), p.text)],
    );
    let hash = c.hash.get(..8).unwrap_or(&c.hash);
    let meta = format!("   {}  ·  {}", c.author, c.date);
    widgets::text_line(
        ui.painter(),
        pos2(rect.left() + 10.0, rect.bottom() - 11.0),
        width,
        &[
            (hash, FontId::monospace(TextSize::XS), p.text_dim),
            (&meta, FontId::proportional(TextSize::SM), p.text_dim),
        ],
    );
    let mut action = None;
    if response.clicked() {
        action = Some(CommitAction::ToggleSelect);
    }
    response.context_menu(|ui| {
        let label = if selected { "Show all branch changes" } else { "View commit files" };
        if ui.button(label).clicked() {
            action = Some(CommitAction::ToggleSelect);
            ui.close();
        }
        if ui.button("Copy hash").clicked() {
            action = Some(CommitAction::CopyHash);
            ui.close();
        }
    });
    action
}

fn draw_splitter(
    ui: &mut egui::Ui,
    height: f32,
    current_width: f32,
    min_width: f32,
    max_width: f32,
    stored: &mut Option<f32>,
) {
    let p = Palette::of(ui);
    let (split_rect, split_resp) =
        ui.allocate_exact_size(vec2(SPLITTER_W, height), Sense::click_and_drag());
    let active = split_resp.hovered() || split_resp.dragged();
    if active {
        ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
    }
    let stroke = if active {
        Stroke::new(2.0, p.accent)
    } else {
        Stroke::new(1.0, p.border)
    };
    ui.painter().vline(split_rect.center().x, split_rect.y_range(), stroke);
    if split_resp.double_clicked() {
        *stored = None;
    } else {
        let dx = split_resp.drag_delta().x;
        if dx != 0.0 {
            *stored = Some((current_width + dx).clamp(min_width, max_width));
        }
    }
}

impl App {
    /// Compare `other` against the checked out branch.
    pub(crate) fn compare_with_current(&mut self, other: String) {
        let current = self
            .selected_status()
            .filter(|s| !s.detached)
            .map_or_else(|| "HEAD".to_owned(), |s| s.branch.clone());
        self.view.compare.left = current;
        self.view.compare.right = other;
        self.view.compare.result = Slot::default();
        self.view.compare.reset_selection();
        self.go(Page::Compare);
    }

    pub(crate) fn request_comparison(&mut self) {
        let Some(repo) = self.selected().cloned() else {
            return;
        };
        self.view.compare.repo = Some(repo.clone());
        if self.view.compare.left.is_empty()
            && let Some(s) = self.selected_status()
        {
            self.view.compare.left = if s.detached { "HEAD".into() } else { s.branch.clone() };
        }
        let c = &self.view.compare;
        if c.left.is_empty() || c.right.is_empty() {
            return;
        }
        let (left, right, merge_base) = (c.left.clone(), c.right.clone(), c.merge_base);
        let id = self.id();
        self.view.compare.result.start(id);
        self.jobs
            .load(id, move || Data::Comparison(git::compare(&repo, &left, &right, merge_base)));
    }

    fn select_compare_commit(&mut self, hash: String) {
        let Some(repo) = self.selected().cloned() else {
            return;
        };
        self.view.compare.repo = Some(repo.clone());
        self.view.compare.selected_commit = Some(hash.clone());
        self.view.compare.selected_file = None;
        self.view.compare.diff = None;
        let id = self.id();
        self.view.compare.commit_files.start(id);
        self.jobs.load(id, move || Data::CompareCommitFiles(git::commit_files(&repo, &hash)));
    }

    pub(crate) fn compare_ui(&mut self, ui: &mut egui::Ui) {
        let p = Palette::of(ui);
        let loading = self.view.compare.result.loading || self.view.compare.commit_files.loading;
        widgets::page_header(ui, "Compare", loading, |_| {});
        let mut changed = false;
        let repo = self.selected().cloned();
        if repo.is_some() {
            self.view.compare.repo = repo.clone();
        }
        let refs: Vec<(&str, bool)> = self
            .view
            .branches
            .iter()
            .map(|b| {
                let fav = repo
                    .as_ref()
                    .is_some_and(|r| self.settings.is_favorite_branch(r, &b.name));
                (b.name.as_str(), fav)
            })
            .collect();
        let c = &mut self.view.compare;
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("Base").color(p.text_dim));
            changed |= ref_picker(ui, "compare-left", &mut c.left, &mut c.left_query, &refs);
            if ui.button("⇄").on_hover_text("Swap").clicked() {
                std::mem::swap(&mut c.left, &mut c.right);
                changed = true;
            }
            ui.label(RichText::new("Compare").color(p.text_dim));
            changed |= ref_picker(ui, "compare-right", &mut c.right, &mut c.right_query, &refs);
            changed |= ui
                .checkbox(&mut c.merge_base, "Since common ancestor").pointer()
                .on_hover_text("Only what the compared side changed, like a pull request")
                .changed();
        });
        ui.add_space(Space::SM);
        if changed {
            self.view.compare.result = Slot::default();
            self.view.compare.reset_selection();
            self.request_comparison();
        }

        let c = &self.view.compare;
        if c.left.is_empty() || c.right.is_empty() {
            widgets::empty_state(ui, "Choose two refs", "Pick a base and a branch to compare.");
            return;
        }
        let (left, right, merge_base) = (c.left.clone(), c.right.clone(), c.merge_base);
        let Some(result) = slot_content(ui, &c.result).cloned() else {
            return;
        };

        let avail_w = ui.available_width();
        let height = ui.available_height();
        let spacing = ui.spacing().item_spacing.x;
        let min_commits = 200.0;
        let min_files = 180.0;
        let min_diff = 280.0;
        let overhead = 2.0 * SPLITTER_W + 4.0 * spacing;

        let max_commits = (avail_w - overhead - min_files - min_diff).max(min_commits);
        let default_commits = (avail_w * 0.26).clamp(min_commits, max_commits);
        let commits_w = self
            .view
            .compare
            .commits_split_width
            .unwrap_or(default_commits)
            .clamp(min_commits, max_commits);

        let max_files = (avail_w - overhead - commits_w - min_diff).max(min_files);
        let default_files = (avail_w * 0.22).clamp(min_files, max_files);
        let files_w = self
            .view
            .compare
            .files_split_width
            .unwrap_or(default_files)
            .clamp(min_files, max_files);

        let mut clicked_commit: Option<String> = None;
        let mut copy_hash: Option<String> = None;
        let mut clear_commit = false;
        let mut select_file: Option<FileChange> = None;
        let mut open_fullscreen: Option<(Vec<FileChange>, usize, bool)> = None;
        let mut reveal: Option<String> = None;
        let mut next_commits_split = self.view.compare.commits_split_width;
        let mut next_files_split = self.view.compare.files_split_width;

        let selected_commit = self.view.compare.selected_commit.clone();
        let selected_file = self.view.compare.selected_file.clone();
        let overlay_file = match self.active_overlay_kind() {
            Some(OverlayKind::CommitFile { path, .. })
            | Some(OverlayKind::RangeFile { path, .. }) => Some(path.clone()),
            _ => None,
        };
        let active_file = overlay_file.or(selected_file);

        let mut diff_event = FeatureEvent::None;

        ui.horizontal_top(|ui| {
            // Left pane: commits only in right / only in left.
            ui.allocate_ui_with_layout(
                vec2(commits_w, height),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    ui.set_min_size(vec2(commits_w, height));
                    ui.spacing_mut().item_spacing.y = 0.0;
                    egui::ScrollArea::vertical()
                        .id_salt("compare-commits")
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            for (title, commits) in [
                                (format!("Only in {}", short(&right)), &result.only_right),
                                (format!("Only in {}", short(&left)), &result.only_left),
                            ] {
                                ui.label(
                                    RichText::new(format!("{title}  ·  {}", commits.len()))
                                        .font(semibold(TextSize::SM))
                                        .color(p.text_dim),
                                );
                                ui.add_space(Space::XS);
                                for commit in commits {
                                    let is_sel = selected_commit.as_deref() == Some(&commit.hash);
                                    if let Some(action) = commit_row(ui, commit, is_sel) {
                                        match action {
                                            CommitAction::ToggleSelect => {
                                                if is_sel {
                                                    clear_commit = true;
                                                } else {
                                                    clicked_commit = Some(commit.hash.clone());
                                                }
                                            }
                                            CommitAction::CopyHash => {
                                                copy_hash = Some(commit.hash.clone());
                                            }
                                        }
                                    }
                                }
                                if commits.is_empty() {
                                    ui.colored_label(p.text_dim, "No commits");
                                }
                                ui.add_space(Space::SM);
                            }
                        });
                },
            );

            draw_splitter(ui, height, commits_w, min_commits, max_commits, &mut next_commits_split);

            // Middle pane: changed files (either whole comparison or selected commit).
            ui.allocate_ui_with_layout(
                vec2(files_w, height),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    ui.set_min_size(vec2(files_w, height));
                    let active_files: Option<&[FileChange]> = if selected_commit.is_some() {
                        slot_content(ui, &self.view.compare.commit_files).map(Vec::as_slice)
                    } else {
                        Some(result.files.as_slice())
                    };

                    if let Some(hash) = &selected_commit {
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(format!(
                                    "Commit {}  ·  {} file(s)",
                                    short(hash),
                                    active_files.map_or(0, |f| f.len())
                                ))
                                .font(semibold(TextSize::SM))
                                .color(p.text_dim),
                            );
                            if ui
                                .small_button("All changes")
                                .on_hover_text("Return to full branch comparison")
                                .clicked()
                            {
                                clear_commit = true;
                            }
                        });
                    } else {
                        ui.label(
                            RichText::new(format!("{} changed file(s)", result.files.len()))
                                .font(semibold(TextSize::SM))
                                .color(p.text_dim),
                        );
                    }

                    if let Some(files) = active_files {
                        let files_vec = files.to_vec();
                        ui.spacing_mut().item_spacing.y = 0.0;
                        egui::ScrollArea::vertical()
                            .id_salt("compare-files")
                            .auto_shrink([false, false])
                            .show_rows(ui, FILE_ROW, files.len(), |ui, range| {
                                for idx in range {
                                    let file = &files[idx];
                                    let (rect, response) = ui.allocate_exact_size(
                                        vec2(ui.available_width(), FILE_ROW),
                                        Sense::click(),
                                    );
                                    let response = response.pointer();
                                    if active_file.as_ref() == Some(&file.path) {
                                        ui.painter().rect_filled(rect, Radius::MD, p.selected);
                                    } else if response.hovered() {
                                        ui.painter().rect_filled(rect, Radius::MD, p.hover);
                                    }
                                    widgets::file_row(ui, rect, file, 0.0);
                                    let response = response.on_hover_text(format!(
                                        "{}\nClick to preview, double-click for full-screen diff\nCtrl+Click or Middle-click to open in new tab",
                                        file.path
                                    ));
                                    let cmd = ui.input(|i| i.modifiers.command);
                                    if response.middle_clicked()
                                        || response.double_clicked()
                                        || (response.clicked() && cmd)
                                    {
                                        open_fullscreen = Some((files_vec.clone(), idx, true));
                                    } else if response.clicked() {
                                        select_file = Some(file.clone());
                                    }
                                    response.context_menu(|ui| {
                                        if ui.button("Open full-screen diff").clicked() {
                                            open_fullscreen = Some((files_vec.clone(), idx, false));
                                            ui.close();
                                        }
                                        if ui.button("Open diff in new tab").clicked() {
                                            open_fullscreen = Some((files_vec.clone(), idx, true));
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
                    }
                },
            );

            draw_splitter(ui, height, files_w, min_files, max_files, &mut next_files_split);

            // Right pane: embedded DiffTool comparator + full-screen button.
            ui.vertical(|ui| {
                ui.set_min_height(height);
                if let Some(diff) = &mut self.view.compare.diff {
                    let active_files_list: Vec<FileChange> = if selected_commit.is_some() {
                        self.view.compare.commit_files.items().cloned().unwrap_or_default()
                    } else {
                        result.files.clone()
                    };
                    let current_idx = self
                        .view
                        .compare
                        .selected_file
                        .as_deref()
                        .and_then(|p| active_files_list.iter().position(|f| f.path == p));
                    ui.horizontal(|ui| {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if let Some(idx) = current_idx
                                && ui
                                    .button("⤢ Full screen")
                                    .on_hover_text("Open diff in full-screen view")
                                    .clicked()
                            {
                                open_fullscreen = Some((active_files_list, idx, false));
                            }
                        });
                    });
                    ui.push_id(
                        (&self.view.compare.selected_commit, &self.view.compare.selected_file),
                        |ui| {
                            diff_event = diff.show(ui);
                        },
                    );
                } else {
                    widgets::empty_state(
                        ui,
                        "Select a file",
                        "Click a changed file to inspect its diff, or double-click for full screen.",
                    );
                }
            });
        });

        self.view.compare.commits_split_width = next_commits_split;
        self.view.compare.files_split_width = next_files_split;

        if let Some(hash) = copy_hash {
            ui.ctx().copy_text(hash);
            self.toasts.push(ToastKind::Success, "Commit hash copied", "");
        }
        if clear_commit {
            self.view.compare.reset_selection();
            self.view.compare.on_comparison_loaded(ui.ctx());
        } else if let Some(hash) = clicked_commit {
            self.select_compare_commit(hash);
        }

        if let Some(file) = select_file {
            if let Some(hash) = &self.view.compare.selected_commit {
                let source = git::DiffSource::Commit(hash.clone());
                self.view.compare.set_diff(file, source, ui.ctx());
            } else {
                let base = result.merge_base.clone().filter(|_| merge_base).unwrap_or(left.clone());
                let source = git::DiffSource::Range(base, right.clone());
                self.view.compare.set_diff(file, source, ui.ctx());
            }
        }

        if let Some((files, index, force_new_tab)) = open_fullscreen {
            if let Some(hash) = self.view.compare.selected_commit.clone() {
                self.open_readonly_in_list_in_tab(files, index, hash, force_new_tab);
            } else {
                let base = result.merge_base.clone().filter(|_| merge_base).unwrap_or(left);
                self.open_range_in_list_in_tab(files, index, base, right, force_new_tab);
            }
        }

        if let Some(path) = reveal
            && let Some(repo) = self.selected().cloned()
        {
            self.jobs.reveal_in_explorer(repo.join(path));
        }

        match diff_event {
            FeatureEvent::None | FeatureEvent::Close | FeatureEvent::Changed => {}
            FeatureEvent::Toast { error, text } => {
                let kind = if error { ToastKind::Error } else { ToastKind::Success };
                let (title, body) = text.split_once('\n').unwrap_or((&text, ""));
                self.toasts.push(kind, title, body);
            }
            FeatureEvent::Open(view) => {
                self.open_boxed_overlay(OverlayKind::Other, view);
            }
        }
    }
}
