//! Repository File Explorer (`Page::Files`) and Quick Open (`Ctrl+P`).
//!
//! Lets users browse the repository folder/file tree, fuzzy-search files with
//! `Ctrl+P`, and inspect a file's Git Blame alongside its File History at the bottom.

use crate::ui::widgets::Pointer as _;
use crate::theme::{Radius, Space, TextSize};
use crate::app::App;
use crate::model::ChangeKind;
use crate::settings_db::ShortcutAction;
use crate::theme::Palette;
use crate::ui::features::{BlameView, Feature, FeatureEvent, Goto, HistoryView};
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
    /// Formatted Markdown.
    Preview,
}

/// A Markdown file parsed for the preview.
struct Preview {
    path: String,
    modified: Option<std::time::SystemTime>,
    blocks: Vec<crate::ui::markdown::Block>,
    error: Option<String>,
}

/// State for the Repository Files page (`Page::Files`).
pub struct FilesState {
    pub selected_file: Option<String>,
    pub filter: String,
    pub expanded_dirs: HashSet<String>,
    pub mode: FileViewMode,
    scroll_to_selected: bool,
    /// Line to show once the code of the selected file is on screen.
    pub goto: Option<Goto>,
    preview: Option<Preview>,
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
            goto: None,
            preview: None,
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

/// Result of matching a file path against a Quick Open query.
struct FileMatch {
    score: i32,
    name_highlights: Vec<bool>,
    dir_highlights: Vec<bool>,
}

fn filename_bonus(name_l: &str, term_l: &str) -> i32 {
    if name_l == term_l {
        10_000
    } else if name_l.starts_with(term_l) {
        4_000
    } else if name_l.contains(term_l) {
        1_500
    } else {
        0
    }
}
fn match_score(path: &str, query: &str) -> Option<i32> {
    match_file(path, query).map(|m| m.score)
}

/// Match a path against a VS Code-style space-separated fuzzy query.
///
/// Each whitespace-separated term must match either the filename or the full
/// path (with `\` normalized to `/`). Terms matching in the filename rank
/// significantly higher than path-only matches.
fn match_file(path: &str, query: &str) -> Option<FileMatch> {
    let (dir, name) = widgets::split_path(path);
    let dir_char_len = dir.chars().count();
    let name_char_len = name.chars().count();
    let mut dir_highlights = vec![false; dir_char_len];
    let mut name_highlights = vec![false; name_char_len];

    let terms: Vec<&str> = query.split_whitespace().collect();
    if terms.is_empty() {
        return Some(FileMatch {
            score: 0,
            name_highlights,
            dir_highlights,
        });
    }

    let name_l = name.to_lowercase();
    let mut total_score = 0i32;

    for term in terms {
        let term_norm = term.replace('\\', "/");
        let term_l = term_norm.to_lowercase();
        let is_path_term = term_norm.contains('/');

        if !is_path_term {
            let name_match = fuzzy_match_dp(name, &term_norm);
            let path_match = fuzzy_match_dp(path, &term_norm);

            match (name_match, path_match) {
                (Some((n_dp, n_idx)), Some((p_dp, p_idx))) => {
                    let bonus = filename_bonus(&name_l, &term_l);
                    // Prefer filename matches unless the full path has a noticeably
                    // stronger (e.g. contiguous word-boundary) match in the directory.
                    if bonus > 0 || n_dp + 20 >= p_dp {
                        total_score += 5_000 + bonus + n_dp;
                        for idx in n_idx {
                            if let Some(slot) = name_highlights.get_mut(idx) {
                                *slot = true;
                            }
                        }
                    } else {
                        total_score += 500 + p_dp;
                        mark_path_highlights(
                            &p_idx,
                            dir_char_len,
                            &mut dir_highlights,
                            &mut name_highlights,
                        );
                    }
                    continue;
                }
                (Some((n_dp, n_idx)), None) => {
                    let bonus = filename_bonus(&name_l, &term_l);
                    total_score += 5_000 + bonus + n_dp;
                    for idx in n_idx {
                        if let Some(slot) = name_highlights.get_mut(idx) {
                            *slot = true;
                        }
                    }
                    continue;
                }
                (None, Some((p_dp, p_idx))) => {
                    total_score += 500 + p_dp;
                    mark_path_highlights(
                        &p_idx,
                        dir_char_len,
                        &mut dir_highlights,
                        &mut name_highlights,
                    );
                    continue;
                }
                (None, None) => return None,
            }
        }

        let (dp_score, indices) = fuzzy_match_dp(path, &term_norm)?;
        total_score += 1_000 + dp_score;
        mark_path_highlights(
            &indices,
            dir_char_len,
            &mut dir_highlights,
            &mut name_highlights,
        );
    }

    total_score -= (name_char_len as i32) * 2 + (path.chars().count() as i32);
    Some(FileMatch {
        score: total_score,
        name_highlights,
        dir_highlights,
    })
}

fn is_subsequence(haystack_lower: &[char], needle_lower: &[char]) -> bool {
    let mut ni = 0;
    for &hc in haystack_lower {
        if hc == needle_lower[ni] {
            ni += 1;
            if ni == needle_lower.len() {
                return true;
            }
        }
    }
    false
}

fn normalize_lower_char(c: char) -> char {
    if c == '\\' {
        '/'
    } else {
        c.to_lowercase().next().unwrap_or(c)
    }
}

/// Optimal subsequence matcher using dynamic programming (VS Code-style scoring).
///
/// Prefers consecutive matches, word/CamelCase/path-separator boundaries, and
/// exact case matches, returning the highest-scoring alignment's char indices.
fn fuzzy_match_dp(haystack: &str, needle: &str) -> Option<(i32, Vec<usize>)> {
    let h_orig: Vec<char> = haystack.chars().collect();
    let n_orig: Vec<char> = needle.chars().collect();
    if n_orig.is_empty() {
        return Some((0, Vec::new()));
    }
    if n_orig.len() > h_orig.len() {
        return None;
    }

    let h_low: Vec<char> = h_orig.iter().map(|&c| normalize_lower_char(c)).collect();
    let n_low: Vec<char> = n_orig.iter().map(|&c| normalize_lower_char(c)).collect();
    if !is_subsequence(&h_low, &n_low) {
        return None;
    }

    let h = h_low.len();
    let n = n_low.len();
    if h > 512 || n > 64 {
        return fuzzy_match_greedy(&h_orig, &h_low, &n_low);
    }

    let mut boundary = vec![0i32; h];
    for j in 0..h {
        boundary[j] = if j == 0 {
            8
        } else {
            let prev = h_orig[j - 1];
            let curr = h_orig[j];
            if prev == '/' || prev == '\\' {
                8
            } else if matches!(prev, '_' | '-' | '.' | ' ') {
                6
            } else if prev.is_lowercase() && curr.is_uppercase() {
                6
            } else if prev.is_alphabetic() && curr.is_ascii_digit() {
                4
            } else {
                0
            }
        };
    }

    const BASE: i32 = 10;
    const CONSECUTIVE_BONUS: i32 = 14;
    const EXACT_CASE_BONUS: i32 = 1;
    const NEG_INF: i32 = i32::MIN / 4;

    let mut parents = vec![-1isize; n * h];
    let mut prev_match = vec![NEG_INF; h];
    for j in 0..h {
        if h_low[j] == n_low[0] {
            let case_b = if h_orig[j] == n_orig[0] { EXACT_CASE_BONUS } else { 0 };
            prev_match[j] = BASE + boundary[j] + case_b - (j as i32) / 8;
        }
    }

    let mut prev_best = vec![NEG_INF; h];
    let mut prev_best_idx = vec![-1isize; h];
    prev_best[0] = prev_match[0];
    prev_best_idx[0] = if prev_match[0] > NEG_INF { 0 } else { -1 };
    for j in 1..h {
        if prev_match[j] > prev_best[j - 1] {
            prev_best[j] = prev_match[j];
            prev_best_idx[j] = j as isize;
        } else {
            prev_best[j] = prev_best[j - 1];
            prev_best_idx[j] = prev_best_idx[j - 1];
        }
    }

    for i in 1..n {
        let mut curr_match = vec![NEG_INF; h];
        for j in i..h {
            if h_low[j] == n_low[i] {
                let case_b = if h_orig[j] == n_orig[i] { EXACT_CASE_BONUS } else { 0 };
                let mut best_s = NEG_INF;
                let mut best_p = -1isize;

                if prev_match[j - 1] > NEG_INF {
                    let s = prev_match[j - 1] + BASE + CONSECUTIVE_BONUS + case_b;
                    if s > best_s {
                        best_s = s;
                        best_p = (j - 1) as isize;
                    }
                }
                if j >= 2 && prev_best[j - 2] > NEG_INF {
                    let s = prev_best[j - 2] + BASE + boundary[j] + case_b;
                    if s > best_s {
                        best_s = s;
                        best_p = prev_best_idx[j - 2];
                    }
                }

                curr_match[j] = best_s;
                parents[i * h + j] = best_p;
            }
        }

        prev_best[0] = curr_match[0];
        prev_best_idx[0] = if curr_match[0] > NEG_INF { 0 } else { -1 };
        for j in 1..h {
            if curr_match[j] > prev_best[j - 1] {
                prev_best[j] = curr_match[j];
                prev_best_idx[j] = j as isize;
            } else {
                prev_best[j] = prev_best[j - 1];
                prev_best_idx[j] = prev_best_idx[j - 1];
            }
        }
        prev_match = curr_match;
    }

    let final_score = prev_best[h - 1];
    if final_score <= NEG_INF {
        return None;
    }

    let mut indices = vec![0usize; n];
    let mut cur = prev_best_idx[h - 1];
    for i in (0..n).rev() {
        let j = cur as usize;
        indices[i] = j;
        cur = parents[i * h + j];
    }

    Some((final_score, indices))
}

fn mark_path_highlights(
    indices: &[usize],
    dir_char_len: usize,
    dir_highlights: &mut [bool],
    name_highlights: &mut [bool],
) {
    for &idx in indices {
        if idx < dir_char_len {
            dir_highlights[idx] = true;
        } else if dir_char_len == 0 {
            if let Some(slot) = name_highlights.get_mut(idx) {
                *slot = true;
            }
        } else if idx > dir_char_len {
            // Skip the '/' separator at `dir_char_len`.
            if let Some(slot) = name_highlights.get_mut(idx - dir_char_len - 1) {
                *slot = true;
            }
        }
    }
}

fn fuzzy_match_greedy(
    h_orig: &[char],
    h_low: &[char],
    n_low: &[char],
) -> Option<(i32, Vec<usize>)> {
    let mut indices = Vec::with_capacity(n_low.len());
    let mut ni = 0;
    let mut score = 0i32;
    let mut prev_matched = false;
    let mut prev_sep = true;
    for (j, &hc) in h_low.iter().enumerate() {
        if ni < n_low.len() && hc == n_low[ni] {
            score += 10 + if prev_matched { 14 } else { 0 } + if prev_sep { 8 } else { 0 };
            indices.push(j);
            prev_matched = true;
            ni += 1;
        } else {
            prev_matched = false;
        }
        prev_sep = matches!(h_orig[j], '/' | '\\' | '_' | '-' | '.');
    }
    if ni == n_low.len() {
        Some((score - h_low.len() as i32, indices))
    } else {
        None
    }
}

fn build_highlight_parts<'a>(
    text: &'a str,
    highlights: &[bool],
    normal_font: &FontId,
    normal_color: Color32,
    highlight_font: &FontId,
    highlight_color: Color32,
) -> Vec<(&'a str, FontId, Color32)> {
    let mut parts = Vec::new();
    let mut run_start = 0usize;
    let mut run_hl = false;
    let mut has_run = false;

    for (ci, (byte_idx, _)) in text.char_indices().enumerate() {
        let hl = highlights.get(ci).copied().unwrap_or(false);
        if !has_run {
            run_start = byte_idx;
            run_hl = hl;
            has_run = true;
        } else if hl != run_hl {
            let (font, color) = if run_hl {
                (highlight_font.clone(), highlight_color)
            } else {
                (normal_font.clone(), normal_color)
            };
            parts.push((&text[run_start..byte_idx], font, color));
            run_start = byte_idx;
            run_hl = hl;
        }
    }

    if has_run && run_start < text.len() {
        let (font, color) = if run_hl {
            (highlight_font.clone(), highlight_color)
        } else {
            (normal_font.clone(), normal_color)
        };
        parts.push((&text[run_start..], font, color));
    }
    parts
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
        if self.page != Page::Files || self.has_active_view() {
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

        let was_just_opened = palette.focus;
        let mut scored: Vec<(FileMatch, &str)> = files
            .iter()
            .filter_map(|path| match_file(path, &palette.query).map(|m| (m, path.as_str())))
            .collect();
        if !palette.query.trim().is_empty() {
            scored.sort_by(|a, b| {
                Reverse(a.0.score)
                    .cmp(&Reverse(b.0.score))
                    .then_with(|| {
                        widgets::split_path(a.1)
                            .1
                            .len()
                            .cmp(&widgets::split_path(b.1).1.len())
                    })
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

        let win_resp = egui::Window::new("quick_open_file")
            .title_bar(false)
            .resizable(false)
            .collapsible(false)
            .anchor(Align2::CENTER_TOP, vec2(0.0, 56.0))
            .fixed_size(vec2(580.0, 400.0))
            .frame(
                egui::Frame::window(&ctx.global_style())
                    .fill(p.panel_bg)
                    .stroke(egui::Stroke::new(1.0, p.border))
                    .corner_radius(Radius::LG)
                    .inner_margin(10.0),
            )
            .show(ctx, |ui| {
                let edit = ui.add(
                    egui::TextEdit::singleline(&mut palette.query)
                        .id(Id::unique("quick_open_file_input"))
                        .hint_text("Search files by name or path (space-separated)…")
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

                ui.add_space(Space::SM);
                ui.separator();
                ui.add_space(Space::XS);

                if loading && files.is_empty() {
                    ui.add_space(Space::XL);
                    ui.vertical_centered(|ui| {
                        ui.spinner();
                        ui.add_space(Space::SM);
                        ui.colored_label(p.text_dim, "Indexing repository files…");
                    });
                    return;
                }

                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .max_height(320.0)
                    .show(ui, |ui| {
                        let name_font = FontId::proportional(TextSize::MD);
                        let name_hl_font = semibold(TextSize::MD);
                        let dir_font = FontId::proportional(TextSize::SM);
                        let dir_hl_font = semibold(TextSize::SM);

                        for (idx, (fm, path)) in scored.iter().enumerate() {
                            let selected = idx == palette.cursor;
                            let (row_rect, resp) = ui.allocate_exact_size(
                                vec2(ui.available_width(), 28.0),
                                Sense::click(),
                            );
                            let resp = resp.pointer();
                            if selected {
                                resp.scroll_to_me(Some(egui::Align::Center));
                                ui.painter().rect_filled(
                                    row_rect,
                                    6.0,
                                    p.accent.gamma_multiply(0.20),
                                );
                            } else if resp.hovered() {
                                ui.painter().rect_filled(row_rect, Radius::MD, p.hover);
                            }

                            let (dir, name) = widgets::split_path(path);
                            let y = row_rect.center().y;
                            let right_pad = if statuses.contains_key(*path) { 28.0 } else { 10.0 };
                            let name_x = row_rect.left() + 10.0;
                            let max_name_w = (row_rect.right() - right_pad - name_x).max(20.0);

                            let name_parts = build_highlight_parts(
                                name,
                                &fm.name_highlights,
                                &name_font,
                                p.text,
                                &name_hl_font,
                                p.accent,
                            );
                            let name_galley = ui
                                .painter()
                                .layout_job(widgets::elided(max_name_w, &name_parts));
                            let name_w = name_galley.size().x;
                            ui.painter().galley(
                                pos2(name_x, y - name_galley.size().y * 0.5),
                                name_galley,
                                Color32::PLACEHOLDER,
                            );

                            if !dir.is_empty() {
                                let dir_x = name_x + name_w + 10.0;
                                let max_dir_w = (row_rect.right() - right_pad - dir_x).max(0.0);
                                if max_dir_w > 20.0 {
                                    let dir_parts = build_highlight_parts(
                                        dir,
                                        &fm.dir_highlights,
                                        &dir_font,
                                        p.text_dim,
                                        &dir_hl_font,
                                        p.accent,
                                    );
                                    widgets::text_line(
                                        ui.painter(),
                                        pos2(dir_x, y),
                                        max_dir_w,
                                        &dir_parts,
                                    );
                                }
                            }

                            if let Some(kind) = statuses.get(*path) {
                                ui.painter().text(
                                    pos2(row_rect.right() - 12.0, y),
                                    Align2::CENTER_CENTER,
                                    kind.letter(),
                                    semibold(TextSize::SM),
                                    widgets::kind_color(&p, *kind),
                                );
                            }

                            if resp.clicked() {
                                picked = Some((*path).to_string());
                                close = true;
                            }
                        }

                        if scored.is_empty() {
                            ui.add_space(Space::LG);
                            ui.vertical_centered(|ui| {
                                ui.colored_label(p.text_dim, "No matching files");
                            });
                        } else if total_matches > scored.len() {
                            ui.add_space(Space::SM);
                            ui.vertical_centered(|ui| {
                                ui.colored_label(
                                    p.text_dim,
                                    format!("Showing {} of {} files — type to narrow", scored.len(), total_matches),
                                );
                            });
                        }
                    });
            });

        if !was_just_opened
            && !close
            && ctx.input(|i| i.pointer.any_pressed())
            && ctx
                .input(|i| i.pointer.interact_pos())
                .is_some_and(|pos| {
                    win_resp
                        .as_ref()
                        .is_some_and(|wr| !wr.response.rect.contains(pos))
                })
        {
            close = true;
        }

        if !close {
            self.file_palette = Some(palette);
        }

        if let Some(path) = picked {
            self.open_repo_file(path);
        }
    }

    /// The file as formatted Markdown; follows changes of the file on disk.
    fn markdown_preview(&mut self, ui: &mut egui::Ui, repo: &std::path::Path, path: &str) {
        let full = repo.join(path);
        let modified = std::fs::metadata(&full).and_then(|m| m.modified()).ok();
        let stale = self
            .view
            .files
            .preview
            .as_ref()
            .is_none_or(|p| p.path != path || p.modified != modified);
        if stale {
            let read = std::fs::read(&full).map(|b| String::from_utf8_lossy(&b).into_owned());
            self.view.files.preview = Some(Preview {
                path: path.to_string(),
                modified,
                blocks: read.as_ref().map(|t| crate::ui::markdown::parse(t)).unwrap_or_default(),
                error: read.err().map(|e| e.to_string()),
            });
        }
        let Some(preview) = &self.view.files.preview else {
            return;
        };
        match &preview.error {
            Some(e) => widgets::empty_state(ui, "Could not read the file", e),
            None => crate::ui::markdown::show(ui, &preview.blocks),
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

        if let Some(blame) = &mut self.view.files.blame
            && let Some(goto) = self.view.files.goto.take()
        {
            blame.show_match(goto);
        }

        let p = Palette::of(ui);
        let mut clicked_file: Option<String> = None;
        let mut reload_files = false;
        let mut tree_action: Option<TreeAction> = None;

        egui::Panel::left("files-tree")
            .resizable(true)
            .default_size(270.0)
            .size_range(180.0..=800.0)
            .frame(egui::Frame::new().fill(p.panel_bg).inner_margin(Margin::same(8)))
            .show(ui, |ui| {
                // Text search replaces the tree in the same panel.
                if self.search.open {
                    self.search_ui(ui);
                    return;
                }
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new("FILES").font(semibold(TextSize::SM)).color(p.text_dim));
                    if let Some(files) = self.view.repo_files.items() {
                        ui.label(
                            egui::RichText::new(format!("({})", files.len()))
                                .font(FontId::proportional(TextSize::XS))
                                .color(p.text_dim),
                        );
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if widgets::icon_button(ui, widgets::Icon::Refresh, "Refresh file list")
                            .clicked()
                        {
                            reload_files = true;
                        }
                        let tip = format!(
                            "Search text in files ({})",
                            self.settings.binding(ShortcutAction::SearchInFiles).format()
                        );
                        if widgets::icon_button(ui, widgets::Icon::Search, &tip).clicked() {
                            self.toggle_search();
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
                ui.add_space(Space::XS);
                let filter_resp = ui.add(
                    egui::TextEdit::singleline(&mut self.view.files.filter)
                        .hint_text("Filter files…  (Ctrl+P)")
                        .desired_width(f32::INFINITY)
                        .margin(egui::Margin::symmetric(8, 5)),
                );
                widgets::active_filter_border(ui, &filter_resp, !self.view.files.filter.trim().is_empty());
                ui.add_space(Space::SM);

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
                                    &mut tree_action,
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
                                ui.add_space(Space::MD);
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
                                        &mut tree_action,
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
        match tree_action {
            Some(TreeAction::CopyPath(path)) => {
                ui.ctx().copy_text(path);
                self.toasts.push(ToastKind::Success, "Path copied", "");
            }
            Some(TreeAction::Remote(path)) => {
                match crate::ui::features::remote_file_url(&repo, &path, None, None, ui.ctx()) {
                    Some(url) => {
                        if let Err(e) = crate::azure::open_in_browser(&url) {
                            self.toasts.push(ToastKind::Error, "Could not open the browser", &e);
                        }
                    }
                    None => self.toasts.push(
                        ToastKind::Error,
                        "No supported remote",
                        "No supported remote configured for this repository",
                    ),
                }
            }
            Some(TreeAction::Reveal(path)) => self.jobs.reveal_in_explorer(repo.join(path)),
            None => {}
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
                let markdown = crate::ui::markdown::is_markdown(&path);
                if self.view.files.mode == FileViewMode::Preview && !markdown {
                    self.view.files.mode = FileViewMode::Code;
                }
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
                    FileViewMode::Blame | FileViewMode::Code | FileViewMode::Preview => {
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
                                ui.label(egui::RichText::new(name).font(semibold(TextSize::MD)).color(p.text));
                                if !subtitle.is_empty() {
                                    ui.label(
                                        egui::RichText::new(&subtitle)
                                            .font(FontId::proportional(TextSize::SM))
                                            .color(p.text_dim),
                                    );
                                }
                            });

                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                // Segmented mode switcher: Blame | Code | History
                                let mut modes = vec![
                                    (FileViewMode::History, "History"),
                                    (FileViewMode::Code, "Code"),
                                    (FileViewMode::Blame, "Blame"),
                                ];
                                if markdown {
                                    modes.push((FileViewMode::Preview, "Preview"));
                                }
                                for (m, label) in modes {
                                    let active = mode == m;
                                    let text = egui::RichText::new(label)
                                        .font(if active { semibold(TextSize::SM) } else { FontId::proportional(TextSize::SM) })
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

                                ui.add_space(Space::SM);

                                match mode {
                                    FileViewMode::Preview => {}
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
                        FileViewMode::Preview => self.markdown_preview(ui, &repo, &path),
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
    action: &mut Option<TreeAction>,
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
        let resp = resp.pointer();
        if resp.hovered() {
            ui.painter().rect_filled(rect, Radius::SM, p.hover);
        }
        let indent = depth as f32 * 14.0 + 6.0;
        let chevron = if is_open { widgets::Icon::ChevronDown } else { widgets::Icon::ChevronRight };
        let slot = egui::Rect::from_center_size(
            pos2(rect.left() + indent + 4.0, rect.center().y),
            vec2(10.0, 10.0),
        );
        widgets::paint_icon(ui.painter(), slot, chevron, p.text_dim);
        let text_color = if contains_selected { p.accent } else { p.text };
        widgets::text_line(
            ui.painter(),
            pos2(rect.left() + indent + 14.0, rect.center().y),
            (rect.width() - indent - 20.0).max(10.0),
            &[(dir_name, FontId::proportional(TextSize::SM), text_color)],
        );
        resp.context_menu(|ui| {
            ui.set_min_width(200.0);
            if ui.button("Copy path").clicked() {
                *action = Some(TreeAction::CopyPath(dir_path.clone()));
                ui.close();
            }
            if ui.button("Reveal in File Explorer").clicked() {
                *action = Some(TreeAction::Reveal(dir_path.clone()));
                ui.close();
            }
        });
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
                action,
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
            action,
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
    action: &mut Option<TreeAction>,
) -> bool {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 22.0), Sense::click());
    let resp = resp.pointer();
    if scroll_to {
        resp.scroll_to_me(Some(egui::Align::Center));
    }
    if selected {
        ui.painter().rect_filled(rect, Radius::SM, p.selected);
    } else if resp.hovered() {
        ui.painter().rect_filled(rect, Radius::SM, p.hover);
    }
    let indent = depth as f32 * 14.0 + 20.0;
    let right_pad = if status.is_some() { 22.0 } else { 8.0 };
    let color = if selected { p.text } else { p.text_dim };
    let font = if selected { semibold(TextSize::SM) } else { FontId::proportional(TextSize::SM) };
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
            semibold(TextSize::XS),
            widgets::kind_color(p, kind),
        );
    }
    resp.context_menu(|ui| {
        ui.set_min_width(200.0);
        if ui.button("Copy path").clicked() {
            *action = Some(TreeAction::CopyPath(full_path.to_string()));
            ui.close();
        }
        ui.separator();
        if ui.button("Open in Remote").clicked() {
            *action = Some(TreeAction::Remote(full_path.to_string()));
            ui.close();
        }
        if ui.button("Reveal in File Explorer").clicked() {
            *action = Some(TreeAction::Reveal(full_path.to_string()));
            ui.close();
        }
    });
    resp.on_hover_text(full_path).clicked()
}

/// What a context menu of the file tree asked for (repo-relative path).
enum TreeAction {
    CopyPath(String),
    Remote(String),
    Reveal(String),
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
    fn match_file_supports_vscode_spaces_and_highlights() {
        let path = "Application/LiveDataProcessorService/LiveDataProcessorService.csproj";
        let m = match_file(path, "live Data pro ser").unwrap();
        let (_, name) = widgets::split_path(path);
        let highlighted: String = name
            .chars()
            .enumerate()
            .filter_map(|(i, c)| m.name_highlights.get(i).copied().unwrap_or(false).then_some(c))
            .collect();
        // DP must pick "Ser" in Service rather than greedy 's' in Processor.
        assert_eq!(highlighted, "LiveDataProSer");
        assert!(m.dir_highlights.iter().all(|&b| !b));

        // Terms can match in any order and across directory + filename.
        let m2 = match_file(path, "app ser").unwrap();
        let (dir, _) = widgets::split_path(path);
        let dir_hl: String = dir
            .chars()
            .enumerate()
            .filter_map(|(i, c)| m2.dir_highlights.get(i).copied().unwrap_or(false).then_some(c))
            .collect();
        assert_eq!(dir_hl, "App");
        assert!(match_file(path, "live missing").is_none());
        assert!(match_file("src/ui/files.rs", "ui\\files").is_some());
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
