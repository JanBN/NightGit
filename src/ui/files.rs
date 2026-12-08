//! Repository File Explorer (`Page::Files`) and Quick Open (`Ctrl+P`).
//!
//! Lets users browse the repository folder/file tree, fuzzy-search files with
//! `Ctrl+P`, and inspect a file's Git Blame alongside its File History at the bottom.

use crate::app::App;
use crate::model::ChangeKind;
use crate::theme::Palette;
use crate::ui::features::{BlameView, Feature, FeatureEvent, HistoryView};
use crate::ui::fonts::semibold;
use crate::ui::nav::{OverlayKind, Page, slot_content};
use crate::ui::toasts::ToastKind;
use crate::ui::widgets;
use egui::{Align2, Color32, FontId, Frame, Id, Key, Margin, Sense, Stroke, pos2, vec2};
use std::cmp::Reverse;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;

/// Quick Open modal (`Ctrl+P`).
#[derive(Default)]
pub struct FilePalette {
    pub query: String,
    pub cursor: usize,
    pub focus: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FileViewMode {
    #[default]
    Blame,
    Code,
    History,
}

/// State for the Repository Files page (`Page::Files`).
pub struct FilesState {
    pub selected_file: Option<String>,
    pub filter: String,
    pub expanded_dirs: HashSet<String>,
    pub mode: FileViewMode,
    scroll_to_selected: bool,
    tree: Option<DirNode>,
    repo_path: Option<PathBuf>,
    blame: Option<BlameView>,
    history: Option<HistoryView>,
    loaded_path: Option<String>,
}

impl Default for FilesState {
    fn default() -> Self {
        Self {
            selected_file: None,
            filter: String::new(),
            expanded_dirs: HashSet::new(),
            mode: FileViewMode::Blame,
            scroll_to_selected: false,
            tree: None,
            repo_path: None,
            blame: None,
            history: None,
            loaded_path: None,
        }
    }
}

impl FilesState {
    pub fn invalidate_tree(&mut self) {
        self.tree = None;
    }

    pub fn refresh_views(&mut self) {
        if let Some(blame) = &mut self.blame {
            blame.refresh();
        }
        if let Some(history) = &mut self.history {
            history.refresh();
        }
    }

    fn clear_repo(&mut self, repo: PathBuf) {
        self.selected_file = None;
        self.filter.clear();
        self.expanded_dirs.clear();
        self.tree = None;
        self.repo_path = Some(repo);
        self.blame = None;
        self.history = None;
        self.loaded_path = None;
    }
}

#[derive(Default)]
struct DirNode {
    dirs: BTreeMap<String, DirNode>,
    files: Vec<(String, String)>,
}

impl DirNode {
    fn build(paths: &[String]) -> Self {
        let mut root = DirNode::default();
        for full in paths {
            let mut node = &mut root;
            let mut parts = full.split('/').peekable();
            while let Some(part) = parts.next() {
                if parts.peek().is_some() {
                    node = node.dirs.entry(part.to_string()).or_default();
                } else {
                    node.files.push((part.to_string(), full.clone()));
                }
            }
        }
        root.sort_files();
        root
    }

    fn sort_files(&mut self) {
        self.files.sort_by(|a, b| a.0.to_lowercase().cmp(&b.0.to_lowercase()).then_with(|| a.0.cmp(&b.0)));
        for child in self.dirs.values_mut() {
            child.sort_files();
        }
    }
}

fn expand_parents(expanded: &mut HashSet<String>, path: &str) {
    let mut prefix = String::new();
    let parts: Vec<&str> = path.split('/').collect();
    for part in parts.iter().take(parts.len().saturating_sub(1)) {
        if !prefix.is_empty() {
            prefix.push('/');
        }
        prefix.push_str(part);
        expanded.insert(prefix.clone());
    }
}

/// Score a path against a query (higher = better). Returns `None` if no match.
fn match_score(path: &str, query: &str) -> Option<i32> {
    if query.is_empty() {
        return Some(0);
    }
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return Some(0);
    }
    let (_, name) = widgets::split_path(path);
    let name_l = name.to_lowercase();
    let path_l = path.to_lowercase();

    if name_l == q {
        return Some(10_000);
    }
    if name_l.starts_with(&q) {
        return Some(8_000 - name_l.len() as i32);
    }
    if let Some(pos) = name_l.find(&q) {
        return Some(6_000 - pos as i32 * 10 - name_l.len() as i32);
    }
    if let Some(s) = fuzzy_subsequence(&name_l, &q) {
        return Some(4_000 + s);
    }
    if let Some(pos) = path_l.find(&q) {
        return Some(2_000 - pos as i32 * 2 - path_l.len() as i32);
    }
    if let Some(s) = fuzzy_subsequence(&path_l, &q) {
        return Some(500 + s);
    }
    None
}

fn fuzzy_subsequence(haystack: &str, needle: &str) -> Option<i32> {
    let mut n_chars = needle.chars().peekable();
    let mut score = 0i32;
    let mut prev_matched = false;
    let mut prev_sep = true;

    for h in haystack.chars() {
        let Some(&target) = n_chars.peek() else {
            break;
        };
        if h == target {
            score += 10;
            if prev_matched {
                score += 15;
            }
            if prev_sep {
                score += 20;
            }
            prev_matched = true;
            n_chars.next();
        } else {
            prev_matched = false;
        }
        prev_sep = h == '/' || h == '_' || h == '-' || h == '.';
    }

    if n_chars.peek().is_none() {
        Some(score - haystack.len() as i32)
    } else {
        None
    }
}

fn status_map_for<'a>(
    repos: &'a HashMap<PathBuf, crate::app::RepoState>,
    selected: Option<&PathBuf>,
) -> HashMap<&'a str, ChangeKind> {
    let mut map = HashMap::new();
    let Some(repo) = selected else {
        return map;
    };
    let Some(status) = repos.get(repo).and_then(|r| r.status.as_ref()) else {
        return map;
    };
    for c in &status.unstaged {
        map.insert(c.path.as_str(), c.kind);
    }
    for c in &status.staged {
        map.entry(c.path.as_str()).or_insert(c.kind);
    }
    map
}

impl App {
    pub(crate) fn open_file_palette(&mut self) {
        if self.selected().is_none() {
            return;
        }
        self.file_palette = Some(FilePalette {
            query: String::new(),
            cursor: 0,
            focus: true,
        });
        if self.view.repo_files.data.is_none() && !self.view.repo_files.loading {
            self.load_repo_files();
        }
    }

    pub(crate) fn open_repo_file(&mut self, path: String) {
        let Some(repo) = self.selected().cloned() else {
            return;
        };
        if self.view.files.repo_path.as_ref() != Some(&repo) {
            self.view.files.clear_repo(repo.clone());
        }
        expand_parents(&mut self.view.files.expanded_dirs, &path);
        self.view.files.selected_file = Some(path.clone());
        self.view.files.scroll_to_selected = true;
        if self.view.repo_files.data.is_none() && !self.view.repo_files.loading {
            self.load_repo_files();
        }
        if self.page != Page::Files || self.view.overlay.is_some() {
            self.go(Page::Files);
        }
    }

    pub(crate) fn file_palette_ui(&mut self, ctx: &egui::Context) {
        let Some(mut palette) = self.file_palette.take() else {
            return;
        };
        let p = if ctx.global_style().visuals.dark_mode {
            crate::theme::DARK
        } else {
            crate::theme::LIGHT
        };
        let mut close = false;
        let mut picked: Option<String> = None;

        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape)) {
            close = true;
        }

        let files: Vec<String> = self
            .view
            .repo_files
            .items()
            .cloned()
            .unwrap_or_default();
        let loading = self.view.repo_files.loading || self.view.repo_files.data.is_none();

        let mut scored: Vec<(i32, &str)> = files
            .iter()
            .filter_map(|path| match_score(path, &palette.query).map(|s| (s, path.as_str())))
            .collect();
        if !palette.query.trim().is_empty() {
            scored.sort_by(|a, b| {
                Reverse(a.0)
                    .cmp(&Reverse(b.0))
                    .then_with(|| a.1.len().cmp(&b.1.len()))
                    .then_with(|| a.1.cmp(b.1))
            });
        }
        let total_matches = scored.len();
        scored.truncate(100);

        if !scored.is_empty() {
            if palette.cursor >= scored.len() {
                palette.cursor = scored.len() - 1;
            }
            if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::ArrowDown)) {
                palette.cursor = (palette.cursor + 1) % scored.len();
            }
            if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::ArrowUp)) {
                palette.cursor = palette.cursor.checked_sub(1).unwrap_or(scored.len() - 1);
            }
            if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Enter)) {
                if let Some((_, path)) = scored.get(palette.cursor) {
                    picked = Some((*path).to_string());
                    close = true;
                }
            }
        } else {
            palette.cursor = 0;
        }

        let statuses = status_map_for(&self.repos, self.selected());

        egui::Window::new("quick_open_file")
            .title_bar(false)
            .resizable(false)
            .collapsible(false)
            .anchor(Align2::CENTER_TOP, vec2(0.0, 56.0))
            .fixed_size(vec2(580.0, 400.0))
            .frame(
                egui::Frame::window(&ctx.global_style())
                    .fill(p.panel_bg)
                    .stroke(egui::Stroke::new(1.0, p.border))
                    .corner_radius(10.0)
                    .inner_margin(10.0),
            )
            .show(ctx, |ui| {
                let edit = ui.add(
                    egui::TextEdit::singleline(&mut palette.query)
                        .id(Id::unique("quick_open_file_input"))
                        .hint_text("Search files in repository by name or path…")
                        .desired_width(f32::INFINITY)
                        .margin(egui::Margin::symmetric(10, 8)),
                );
                if palette.focus {
                    edit.request_focus();
                    palette.focus = false;
                }
                if edit.changed() {
                    palette.cursor = 0;
                }

                ui.add_space(6.0);
                ui.separator();
                ui.add_space(4.0);

                if loading && files.is_empty() {
                    ui.add_space(24.0);
                    ui.vertical_centered(|ui| {
                        ui.spinner();
                        ui.add_space(6.0);
                        ui.colored_label(p.text_dim, "Indexing repository files…");
                    });
                    return;
                }

                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .max_height(320.0)
                    .show(ui, |ui| {
                        for (idx, (_, path)) in scored.iter().enumerate() {
                            let selected = idx == palette.cursor;
                            let (row_rect, resp) = ui.allocate_exact_size(
                                vec2(ui.available_width(), 28.0),
                                Sense::click(),
                            );
                            if selected {
                                resp.scroll_to_me(Some(egui::Align::Center));
                                ui.painter().rect_filled(
                                    row_rect,
                                    6.0,
                                    p.accent.gamma_multiply(0.20),
                                );
                            } else if resp.hovered() {
                                ui.painter().rect_filled(row_rect, 6.0, p.hover);
                            }

                            let (dir, name) = widgets::split_path(path);
                            let y = row_rect.center().y;
                            let name_galley = ui.painter().layout_no_wrap(
                                name.to_string(),
                                semibold(13.0),
                                if selected { p.text } else { p.text },
                            );
                            let name_x = row_rect.left() + 10.0;
                            let name_w = name_galley.size().x;
                            ui.painter().galley(
                                pos2(name_x, y - name_galley.size().y * 0.5),
                                name_galley,
                                Color32::TRANSPARENT,
                            );

                            let right_pad = if statuses.contains_key(*path) { 28.0 } else { 10.0 };
                            if !dir.is_empty() {
                                let dir_x = name_x + name_w + 10.0;
                                let max_dir_w = (row_rect.right() - right_pad - dir_x).max(0.0);
                                if max_dir_w > 20.0 {
                                    widgets::text_line(
                                        ui.painter(),
                                        pos2(dir_x, y),
                                        max_dir_w,
                                        &[(dir, FontId::proportional(11.5), p.text_dim)],
                                    );
                                }
                            }

                            if let Some(kind) = statuses.get(*path) {
                                ui.painter().text(
                                    pos2(row_rect.right() - 12.0, y),
                                    Align2::CENTER_CENTER,
                                    kind.letter(),
                                    semibold(11.5),
                                    widgets::kind_color(&p, *kind),
                                );
                            }

                            if resp.clicked() {
                                picked = Some((*path).to_string());
                                close = true;
                            }
                        }

                        if scored.is_empty() {
                            ui.add_space(16.0);
                            ui.vertical_centered(|ui| {
                                ui.colored_label(p.text_dim, "No matching files");
                            });
                        } else if total_matches > scored.len() {
                            ui.add_space(6.0);
                            ui.vertical_centered(|ui| {
                                ui.colored_label(
                                    p.text_dim,
                                    format!("Showing {} of {} files — type to narrow", scored.len(), total_matches),
                                );
                            });
                        }
                    });
            });

        if !close {
            self.file_palette = Some(palette);
        }

        if let Some(path) = picked {
            self.open_repo_file(path);
        }
    }

    pub(crate) fn files_ui(&mut self, ui: &mut egui::Ui) {
        let Some(repo) = self.selected().cloned() else {
            widgets::empty_state(ui, "No repository selected", "Open a repository to browse files.");
            return;
        };

        if self.view.files.repo_path.as_ref() != Some(&repo) {
            self.view.files.clear_repo(repo.clone());
        }

        // Sync BlameView + HistoryView when selected_file changes.
        if self.view.files.selected_file != self.view.files.loaded_path {
            self.view.files.loaded_path = self.view.files.selected_file.clone();
            if let Some(path) = self.view.files.selected_file.clone() {
                self.view.files.blame =
                    Some(BlameView::new(repo.clone(), path.clone(), None, ui.ctx()).embedded());
                self.view.files.history =
                    Some(HistoryView::new(repo.clone(), path, ui.ctx()).embedded());
            } else {
                self.view.files.blame = None;
                self.view.files.history = None;
            }
        }

        let p = Palette::of(ui);
        let mut clicked_file: Option<String> = None;
        let mut reload_files = false;

        egui::Panel::left("files-tree")
            .resizable(true)
            .default_size(270.0)
            .size_range(180.0..=500.0)
            .frame(egui::Frame::new().fill(p.sidebar_bg).inner_margin(Margin::same(8)))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new("FILES").font(semibold(11.5)).color(p.text_dim));
                    if let Some(files) = self.view.repo_files.items() {
                        ui.label(
                            egui::RichText::new(format!("({})", files.len()))
                                .font(FontId::proportional(11.0))
                                .color(p.text_dim),
                        );
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .small_button("↻")
                            .on_hover_text("Refresh file list")
                            .clicked()
                        {
                            reload_files = true;
                        }
                        if !self.view.files.expanded_dirs.is_empty()
                            && ui
                                .small_button("Collapse")
                                .on_hover_text("Collapse all folders")
                                .clicked()
                        {
                            self.view.files.expanded_dirs.clear();
                        }
                    });
                });
                ui.add_space(4.0);
                ui.add(
                    egui::TextEdit::singleline(&mut self.view.files.filter)
                        .hint_text("Filter files…  (Ctrl+P)")
                        .desired_width(f32::INFINITY)
                        .margin(egui::Margin::symmetric(8, 5)),
                );
                ui.add_space(6.0);

                let Some(files) = slot_content(ui, &self.view.repo_files) else {
                    return;
                };
                if self.view.files.tree.is_none() {
                    self.view.files.tree = Some(DirNode::build(files));
                }

                let statuses = status_map_for(&self.repos, Some(&repo));
                let selected_path = self.view.files.selected_file.clone();
                let filter = self.view.files.filter.trim().to_string();
                let scroll_to = std::mem::take(&mut self.view.files.scroll_to_selected);

                egui::ScrollArea::vertical()
                    .id_salt("files-tree-scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        if filter.is_empty() {
                            if let Some(tree) = &self.view.files.tree {
                                render_dir_node(
                                    ui,
                                    tree,
                                    "",
                                    0,
                                    selected_path.as_deref(),
                                    scroll_to,
                                    &statuses,
                                    &mut self.view.files.expanded_dirs,
                                    &mut clicked_file,
                                    &p,
                                );
                            }
                        } else {
                            let mut matches: Vec<(i32, &str)> = files
                                .iter()
                                .filter_map(|path| {
                                    match_score(path, &filter).map(|s| (s, path.as_str()))
                                })
                                .collect();
                            matches.sort_by(|a, b| {
                                Reverse(a.0)
                                    .cmp(&Reverse(b.0))
                                    .then_with(|| a.1.len().cmp(&b.1.len()))
                                    .then_with(|| a.1.cmp(b.1))
                            });
                            matches.truncate(200);
                            if matches.is_empty() {
                                ui.add_space(12.0);
                                ui.vertical_centered(|ui| {
                                    ui.colored_label(p.text_dim, "No matching files");
                                });
                            } else {
                                for (_, path) in matches {
                                    let is_sel = selected_path.as_deref() == Some(path);
                                    if render_file_row(
                                        ui,
                                        path,
                                        path,
                                        0,
                                        is_sel,
                                        is_sel && scroll_to,
                                        statuses.get(path).copied(),
                                        &p,
                                    ) {
                                        clicked_file = Some(path.to_string());
                                    }
                                }
                            }
                        }
                    });
            });

        if reload_files {
            self.view.files.invalidate_tree();
            self.load_repo_files();
        }
        if let Some(path) = clicked_file {
            expand_parents(&mut self.view.files.expanded_dirs, &path);
            self.view.files.selected_file = Some(path);
        }

        // Right side: unified single-header file inspector (Blame / Code / History).
        let mut events: Vec<FeatureEvent> = Vec::new();
        egui::CentralPanel::no_frame()
            .frame(Frame::new().fill(p.bg))
            .show(ui, |ui| {
                let Some(path) = self.view.files.selected_file.clone() else {
                    widgets::empty_state(
                        ui,
                        "Select a file to inspect",
                        "Pick a file from the tree on the left, or press Ctrl+P to search.",
                    );
                    return;
                };

                let (dir, name) = widgets::split_path(&path);
                let mode = self.view.files.mode;
                let rev_label = match self.view.files.blame.as_ref().and_then(|b| b.rev()) {
                    None => "Working tree".to_string(),
                    Some(r) => match r.strip_suffix('^') {
                        Some(h) => format!("Before {}", &h[..h.len().min(7)]),
                        None => format!("At {}", &r[..r.len().min(7)]),
                    },
                };
                let hist_count = self
                    .view
                    .files
                    .history
                    .as_ref()
                    .and_then(|h| h.commit_count())
                    .map(|n| format!("{n} commit(s)"));
                let subtitle = match mode {
                    FileViewMode::History => match (dir.is_empty(), hist_count) {
                        (true, Some(c)) => c,
                        (false, Some(c)) => format!("{dir}   ·   {c}"),
                        (true, None) => String::new(),
                        (false, None) => dir.to_string(),
                    },
                    FileViewMode::Blame | FileViewMode::Code => {
                        if dir.is_empty() {
                            rev_label
                        } else {
                            format!("{dir}   ·   {rev_label}")
                        }
                    }
                };

                let mut next_mode = mode;
                let mut go_back = false;
                let mut go_working_tree = false;
                let mut blame_at_commit: Option<String> = None;
                let mut copy_hash: Option<String> = None;

                egui::Panel::top("files-inspector-header")
                    .frame(
                        Frame::new()
                            .fill(p.panel_bg)
                            .inner_margin(Margin::symmetric(12, 8)),
                    )
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 1.0;
                                ui.label(egui::RichText::new(name).font(semibold(14.0)).color(p.text));
                                if !subtitle.is_empty() {
                                    ui.label(
                                        egui::RichText::new(&subtitle)
                                            .font(FontId::proportional(11.5))
                                            .color(p.text_dim),
                                    );
                                }
                            });

                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                // Segmented mode switcher: Blame | Code | History
                                for (m, label) in [
                                    (FileViewMode::History, "History"),
                                    (FileViewMode::Code, "Code"),
                                    (FileViewMode::Blame, "Blame"),
                                ] {
                                    let active = mode == m;
                                    let text = egui::RichText::new(label)
                                        .font(if active { semibold(12.5) } else { FontId::proportional(12.5) })
                                        .color(if active { p.text } else { p.text_dim });
                                    let btn = egui::Button::new(text)
                                        .fill(if active { p.accent.gamma_multiply(0.22) } else { Color32::TRANSPARENT })
                                        .stroke(Stroke::new(
                                            1.0,
                                            if active { p.accent.gamma_multiply(0.55) } else { p.border },
                                        ));
                                    if ui.add(btn).clicked() {
                                        next_mode = m;
                                    }
                                }

                                ui.add_space(8.0);

                                match mode {
                                    FileViewMode::Blame | FileViewMode::Code => {
                                        if let Some(blame) = &self.view.files.blame {
                                            if blame.is_busy() {
                                                ui.spinner();
                                            }
                                            if blame.rev().is_some()
                                                && ui.button("Working tree").clicked()
                                            {
                                                go_working_tree = true;
                                            }
                                            if blame.can_go_back() && ui.button("Back").clicked() {
                                                go_back = true;
                                            }
                                        }
                                    }
                                    FileViewMode::History => {
                                        if let Some(history) = &self.view.files.history {
                                            if history.is_busy() {
                                                ui.spinner();
                                            }
                                            let selected_rev = history.selected_revision();
                                            if ui
                                                .add_enabled(
                                                    selected_rev.is_some(),
                                                    egui::Button::new("Copy hash"),
                                                )
                                                .clicked()
                                                && let Some(r) = selected_rev
                                            {
                                                copy_hash = Some(r.commit.hash.clone());
                                            }
                                            if ui
                                                .add_enabled(
                                                    selected_rev.is_some(),
                                                    egui::Button::new("Blame at commit"),
                                                )
                                                .clicked()
                                                && let Some(r) = selected_rev
                                            {
                                                blame_at_commit = Some(r.commit.hash.clone());
                                            }
                                        }
                                    }
                                }
                            });
                        });
                    });
                let y = ui.min_rect().bottom();
                ui.painter().hline(ui.max_rect().x_range(), y, Stroke::new(1.0, p.border));

                if next_mode != mode {
                    self.view.files.mode = next_mode;
                }
                if let Some(hash) = copy_hash {
                    ui.ctx().copy_text(hash);
                    self.toasts.push(ToastKind::Success, "Commit hash copied", "");
                }
                if let Some(hash) = blame_at_commit {
                    if let Some(blame) = &mut self.view.files.blame {
                        blame.set_rev(Some(hash));
                    }
                    self.view.files.mode = FileViewMode::Blame;
                }
                if go_back && let Some(blame) = &mut self.view.files.blame {
                    blame.go_back();
                }
                if go_working_tree && let Some(blame) = &mut self.view.files.blame {
                    blame.set_rev(None);
                }

                egui::CentralPanel::no_frame()
                    .frame(Frame::new().fill(p.bg))
                    .show(ui, |ui| match self.view.files.mode {
                        FileViewMode::Blame | FileViewMode::Code => {
                            let show_blame = self.view.files.mode == FileViewMode::Blame;
                            if let Some(blame) = &mut self.view.files.blame {
                                blame.set_show_blame(show_blame);
                                let ev = blame.show(ui);
                                if !matches!(ev, FeatureEvent::None) {
                                    events.push(ev);
                                }
                                if let Some(maybe_hash) = blame.take_history_request() {
                                    if let (Some(hash), Some(history)) =
                                        (maybe_hash, &mut self.view.files.history)
                                    {
                                        history.select_hash(&hash);
                                    }
                                    self.view.files.mode = FileViewMode::History;
                                }
                            }
                        }
                        FileViewMode::History => {
                            if let Some(history) = &mut self.view.files.history {
                                let ev = history.show(ui);
                                if !matches!(ev, FeatureEvent::None) {
                                    events.push(ev);
                                }
                            }
                        }
                    });
            });

        for ev in events {
            match ev {
                FeatureEvent::None | FeatureEvent::Close => {}
                FeatureEvent::Changed => {
                    self.request_status(&repo);
                    self.reload_history();
                    self.load_repo_files();
                    self.view.files.refresh_views();
                }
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
}

#[allow(clippy::too_many_arguments)]
fn render_dir_node(
    ui: &mut egui::Ui,
    node: &DirNode,
    prefix: &str,
    depth: usize,
    selected: Option<&str>,
    scroll_to: bool,
    statuses: &HashMap<&str, ChangeKind>,
    expanded: &mut HashSet<String>,
    clicked_file: &mut Option<String>,
    p: &Palette,
) {
    for (dir_name, child) in &node.dirs {
        let dir_path = if prefix.is_empty() {
            dir_name.clone()
        } else {
            format!("{prefix}/{dir_name}")
        };
        let is_open = expanded.contains(&dir_path);
        let contains_selected = selected.is_some_and(|s| {
            s.strip_prefix(&dir_path).is_some_and(|rest| rest.starts_with('/'))
        });
        let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 22.0), Sense::click());
        if resp.hovered() {
            ui.painter().rect_filled(rect, 4.0, p.hover);
        }
        let indent = depth as f32 * 14.0 + 6.0;
        let chevron = if is_open { "▾" } else { "▸" };
        ui.painter().text(
            pos2(rect.left() + indent, rect.center().y),
            Align2::LEFT_CENTER,
            chevron,
            FontId::proportional(11.0),
            p.text_dim,
        );
        let text_color = if contains_selected { p.accent } else { p.text };
        widgets::text_line(
            ui.painter(),
            pos2(rect.left() + indent + 14.0, rect.center().y),
            (rect.width() - indent - 20.0).max(10.0),
            &[(dir_name, FontId::proportional(12.5), text_color)],
        );
        if resp.clicked() {
            if is_open {
                expanded.remove(&dir_path);
            } else {
                expanded.insert(dir_path.clone());
            }
        }
        if is_open {
            render_dir_node(
                ui,
                child,
                &dir_path,
                depth + 1,
                selected,
                scroll_to,
                statuses,
                expanded,
                clicked_file,
                p,
            );
        }
    }

    for (file_name, full_path) in &node.files {
        let is_sel = selected == Some(full_path.as_str());
        if render_file_row(
            ui,
            file_name,
            full_path,
            depth,
            is_sel,
            is_sel && scroll_to,
            statuses.get(full_path.as_str()).copied(),
            p,
        ) {
            *clicked_file = Some(full_path.clone());
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn render_file_row(
    ui: &mut egui::Ui,
    label: &str,
    full_path: &str,
    depth: usize,
    selected: bool,
    scroll_to: bool,
    status: Option<ChangeKind>,
    p: &Palette,
) -> bool {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 22.0), Sense::click());
    if scroll_to {
        resp.scroll_to_me(Some(egui::Align::Center));
    }
    if selected {
        ui.painter().rect_filled(rect, 4.0, p.selected);
    } else if resp.hovered() {
        ui.painter().rect_filled(rect, 4.0, p.hover);
    }
    let indent = depth as f32 * 14.0 + 20.0;
    let right_pad = if status.is_some() { 22.0 } else { 8.0 };
    let color = if selected { p.text } else { p.text_dim };
    let font = if selected { semibold(12.5) } else { FontId::proportional(12.5) };
    widgets::text_line(
        ui.painter(),
        pos2(rect.left() + indent, rect.center().y),
        (rect.width() - indent - right_pad).max(10.0),
        &[(label, font, color)],
    );
    if let Some(kind) = status {
        ui.painter().text(
            pos2(rect.right() - 10.0, rect.center().y),
            Align2::CENTER_CENTER,
            kind.letter(),
            semibold(11.0),
            widgets::kind_color(p, kind),
        );
    }
    resp.on_hover_text(full_path).clicked()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn match_score_prefers_filename_and_fuzzy() {
        let exact = match_score("src/ui/files.rs", "files.rs").unwrap();
        let prefix = match_score("src/ui/files.rs", "files").unwrap();
        let fuzzy = match_score("src/ui/files.rs", "fls").unwrap();
        let path_only = match_score("src/ui/app.rs", "ui/a").unwrap();
        assert!(exact > prefix);
        assert!(prefix > fuzzy);
        assert!(fuzzy > path_only);
        assert!(match_score("src/app.rs", "zzzz").is_none());
    }

    #[test]
    fn dir_node_builds_hierarchy_and_expands_parents() {
        let paths = vec![
            "Cargo.toml".to_string(),
            "src/app.rs".to_string(),
            "src/ui/files.rs".to_string(),
            "src/ui/mod.rs".to_string(),
        ];
        let tree = DirNode::build(&paths);
        assert_eq!(tree.files.len(), 1);
        assert_eq!(tree.files[0].0, "Cargo.toml");
        let src = tree.dirs.get("src").unwrap();
        assert_eq!(src.files[0].0, "app.rs");
        let ui = src.dirs.get("ui").unwrap();
        assert_eq!(ui.files.len(), 2);

        let mut expanded = HashSet::new();
        expand_parents(&mut expanded, "src/ui/files.rs");
        assert!(expanded.contains("src"));
        assert!(expanded.contains("src/ui"));
        assert!(!expanded.contains("src/ui/files.rs"));
    }
}
