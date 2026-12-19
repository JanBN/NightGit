//! Body of the "Stash changes" dialog: a file table with check boxes, the part
//! of the changes to stash (everything / staged / unstaged / untracked) and
//! the options of `git stash push`.
use crate::git::StashOptions;
use crate::model::{ChangeKind, FileChange, RepoStatus};
use crate::theme::{Palette, Radius, Space, TextSize};
use crate::ui::dialogs::text_input;
use crate::ui::widgets::{self, Pointer as _};
use egui::{Align2, FontId, Rect, Sense, Stroke, StrokeKind, pos2, vec2};
use std::collections::BTreeMap;

const ROW_H: f32 = 24.0;
const CHECK: f32 = 14.0;
const BADGE_W: f32 = 58.0;

/// Which part of the changes goes into the stash.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    /// Staged and unstaged edits (untracked files if asked for).
    All,
    /// What is in the index; the unstaged edits stay in the working tree.
    Staged,
    /// Edits not in the index; staged changes stay.
    Unstaged,
    /// Only new files git does not track yet.
    Untracked,
}

#[derive(Clone, Debug)]
struct Row {
    path: String,
    old_path: Option<String>,
    staged: Option<ChangeKind>,
    /// Includes [`ChangeKind::Untracked`].
    unstaged: Option<ChangeKind>,
    on: bool,
}

impl Row {
    fn untracked(&self) -> bool {
        self.unstaged == Some(ChangeKind::Untracked)
    }
}

#[derive(Clone, Debug)]
pub struct StashDraft {
    pub message: String,
    scope: Scope,
    untracked: bool,
    keep_index: bool,
    keep_working_tree: bool,
    filter: String,
    rows: Vec<Row>,
    /// Unmerged files: git refuses to stash them.
    conflicted: usize,
    /// Row last clicked, for shift-click ranges.
    anchor: Option<usize>,
}

impl StashDraft {
    /// `only`: start with just these files checked (e.g. from a context menu).
    pub fn new(status: &RepoStatus, only: Option<&[FileChange]>) -> Self {
        let mut map: BTreeMap<String, Row> = BTreeMap::new();
        let mut conflicted = std::collections::BTreeSet::new();
        let mut add = |c: &FileChange, staged: bool| {
            if c.kind == ChangeKind::Conflicted {
                conflicted.insert(c.path.clone());
                return;
            }
            let row = map.entry(c.path.clone()).or_insert_with(|| Row {
                path: c.path.clone(),
                old_path: None,
                staged: None,
                unstaged: None,
                on: true,
            });
            if c.old_path.is_some() {
                row.old_path.clone_from(&c.old_path);
            }
            if staged {
                row.staged = Some(c.kind);
            } else {
                row.unstaged = Some(c.kind);
            }
        };
        status.staged.iter().for_each(|c| add(c, true));
        status.unstaged.iter().for_each(|c| add(c, false));
        let rows: Vec<Row> =
            map.into_values().filter(|r| !conflicted.contains(&r.path)).collect();
        let untracked = match only {
            Some(only) => rows.iter().any(|r| r.untracked() && only.iter().any(|c| c.path == r.path)),
            None => rows.iter().any(Row::untracked),
        };
        let mut draft = Self {
            message: String::new(),
            scope: Scope::All,
            untracked,
            keep_index: false,
            keep_working_tree: false,
            filter: String::new(),
            rows,
            conflicted: conflicted.len(),
            anchor: None,
        };
        let snapshot = draft.clone();
        for r in &mut draft.rows {
            let wanted = only.is_none_or(|o| o.iter().any(|c| c.path == r.path));
            r.on = wanted && snapshot.in_scope(r);
        }
        draft
    }

    fn in_scope(&self, r: &Row) -> bool {
        match self.scope {
            Scope::All => !r.untracked() || self.untracked,
            Scope::Staged => r.staged.is_some() && r.unstaged.is_none(),
            Scope::Unstaged => match r.unstaged {
                Some(ChangeKind::Untracked) => self.untracked,
                Some(_) => true,
                None => false,
            },
            Scope::Untracked => r.untracked(),
        }
    }

    fn count(&self, scope: Scope) -> usize {
        match scope {
            Scope::All => self.rows.len(),
            Scope::Staged => {
                self.rows.iter().filter(|r| r.staged.is_some() && r.unstaged.is_none()).count()
            }
            Scope::Unstaged => self
                .rows
                .iter()
                .filter(|r| r.unstaged.is_some_and(|k| k != ChangeKind::Untracked))
                .count(),
            Scope::Untracked => self.rows.iter().filter(|r| r.untracked()).count(),
        }
    }

    fn set_scope(&mut self, scope: Scope) {
        self.scope = scope;
        match scope {
            Scope::Staged => {
                self.untracked = false;
                self.keep_index = false;
            }
            Scope::Untracked => self.untracked = true,
            Scope::All | Scope::Unstaged => {}
        }
        let snapshot = self.clone();
        for r in &mut self.rows {
            r.on = snapshot.in_scope(r);
        }
    }

    fn set_untracked(&mut self, on: bool) {
        self.untracked = on;
        for r in self.rows.iter_mut().filter(|r| r.untracked()) {
            r.on = on;
        }
    }

    fn chosen(&self) -> impl Iterator<Item = &Row> {
        self.rows.iter().filter(|r| r.on && self.in_scope(r))
    }

    fn visible(&self, r: &Row) -> bool {
        let f = self.filter.trim();
        f.is_empty() || r.path.to_lowercase().contains(&f.to_lowercase())
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    pub fn can_confirm(&self) -> bool {
        self.chosen().next().is_some()
    }

    pub fn options(&self) -> StashOptions {
        let everything = self.rows.iter().all(|r| r.on || !self.in_scope(r));
        let mut o = StashOptions {
            message: self.message.trim().to_owned(),
            keep_working_tree: self.keep_working_tree,
            ..Default::default()
        };
        let needs_paths = match self.scope {
            Scope::All => {
                o.include_untracked = self.untracked;
                o.keep_index = self.keep_index;
                !everything
            }
            Scope::Staged => {
                // `git stash --staged` fails as soon as any file has both staged
                // and unstaged edits. For files without unstaged edits a plain
                // path list does the same.
                true
            }
            Scope::Unstaged => {
                o.include_untracked = self.untracked;
                // Keeping the index leaves the staged part of each file in place.
                // git cannot combine that with a path list, so a partial
                // selection stashes whole files.
                o.keep_index = everything;
                !everything
            }
            Scope::Untracked => {
                o.include_untracked = true;
                true
            }
        };
        if needs_paths {
            for r in self.chosen() {
                o.paths.push(r.path.clone());
                o.paths.extend(r.old_path.clone());
            }
        }
        o
    }

    /// Draws the dialog body (below the title).
    pub fn ui(&mut self, ui: &mut egui::Ui) {
        let p = Palette::of(ui);
        text_input(ui, &mut self.message, "Message (optional)");
        ui.add_space(Space::SM);

        // What to stash.
        ui.horizontal(|ui| {
            let mut scope = self.scope;
            for (s, label, tip) in [
                (Scope::All, "All changes", "Staged and unstaged edits"),
                (
                    Scope::Staged,
                    "Staged only",
                    "Only what is staged. Files that also have \
                     unstaged edits are left out: use All changes for those.",
                ),
                (
                    Scope::Unstaged,
                    "Unstaged only",
                    "Only edits that are not staged; staged changes stay as they are",
                ),
                (Scope::Untracked, "Untracked only", "Only new files git does not track yet"),
            ] {
                let n = self.count(s);
                let text = format!("{label} ({n})");
                let r = ui.add_enabled(n > 0, egui::Button::selectable(scope == s, text));
                if r.on_hover_text(tip).pointer().clicked() {
                    scope = s;
                }
            }
            if scope != self.scope {
                self.set_scope(scope);
            }
        });
        ui.add_space(Space::XS);

        // How.
        ui.horizontal_wrapped(|ui| {
            let can_untracked = matches!(self.scope, Scope::All | Scope::Unstaged)
                && self.rows.iter().any(Row::untracked);
            let mut u = self.untracked;
            let r = ui.add_enabled(can_untracked, egui::Checkbox::new(&mut u, "Include untracked files"));
            if r.pointer().changed() {
                self.set_untracked(u);
            }
            let can_keep = self.scope == Scope::All;
            let mut keep = self.keep_index || self.scope == Scope::Unstaged;
            let r = ui.add_enabled(can_keep, egui::Checkbox::new(&mut keep, "Keep staged changes in place"));
            if r.pointer().changed() {
                self.keep_index = keep;
            }
            ui.checkbox(&mut self.keep_working_tree, "Keep changes in working tree (backup copy)")
                .on_hover_text("Saves the stash and applies it again, so your files stay as they are.")
                .pointer();
        });
        ui.add_space(Space::SM);

        // Selection tools.
        ui.horizontal(|ui| {
            crate::ui::widgets::FilterInput::new(&mut self.filter)
                .hint_text("Filter files…")
                .desired_width(180.0)
                .margin(egui::Margin::symmetric(8, 3))
                .active_border()
                .show(ui);
            let mut set_visible: Option<bool> = None;
            if ui.button("Select all").pointer().clicked() {
                set_visible = Some(true);
            }
            if ui.button("Select none").pointer().clicked() {
                set_visible = Some(false);
            }
            let mut invert = false;
            if ui.button("Invert").pointer().clicked() {
                invert = true;
            }
            let snapshot = self.clone();
            for r in &mut self.rows {
                if !snapshot.visible(r) || !snapshot.in_scope(r) {
                    continue;
                }
                if let Some(on) = set_visible {
                    r.on = on;
                } else if invert {
                    r.on = !r.on;
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let total = self.rows.iter().filter(|r| self.in_scope(r)).count();
                let n = self.chosen().count();
                ui.colored_label(p.text_dim, format!("{n} of {total} selected"));
            });
        });
        ui.add_space(Space::XS);

        self.table(ui, &p);

        // Summary.
        ui.add_space(Space::XS);
        let chosen: Vec<&Row> = self.chosen().collect();
        let staged = chosen.iter().filter(|r| r.staged.is_some()).count();
        let unstaged = chosen
            .iter()
            .filter(|r| r.unstaged.is_some_and(|k| k != ChangeKind::Untracked))
            .count();
        let untracked = chosen.iter().filter(|r| r.untracked()).count();
        let mut summary = format!("{} file(s) will be stashed", chosen.len());
        let parts: Vec<String> = [(staged, "staged"), (unstaged, "unstaged"), (untracked, "untracked")]
            .into_iter()
            .filter(|(n, _)| *n > 0)
            .map(|(n, l)| format!("{n} {l}"))
            .collect();
        if !parts.is_empty() {
            summary.push_str(&format!(" ({})", parts.join(", ")));
        }
        ui.label(egui::RichText::new(summary).small().color(p.text_dim));
        let partial = self.scope == Scope::Unstaged
            && !self.options().paths.is_empty()
            && chosen.iter().any(|r| r.staged.is_some());
        if partial {
            ui.label(
                egui::RichText::new(
                    "Not every file is selected: files that are also staged are stashed completely.",
                )
                .small()
                .color(p.modified),
            );
        }
        if self.scope == Scope::Staged {
            let both = self.rows.iter().filter(|r| r.staged.is_some() && r.unstaged.is_some()).count();
            if both > 0 {
                ui.label(
                    egui::RichText::new(format!(
                        "{both} file(s) with staged and unstaged edits are greyed out: \
                         git can only stash those with All changes."
                    ))
                    .small()
                    .color(p.text_dim),
                );
            }
        }
        if self.conflicted > 0 {
            ui.label(
                egui::RichText::new(format!(
                    "{} conflicted file(s) are not listed: resolve them first.",
                    self.conflicted
                ))
                .small()
                .color(p.conflict),
            );
        }
    }

    fn table(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let width = ui.available_width();
        let visible: Vec<usize> = (0..self.rows.len())
            .filter(|&i| self.visible(&self.rows[i]))
            .collect();
        let selectable: Vec<usize> =
            visible.iter().copied().filter(|&i| self.in_scope(&self.rows[i])).collect();

        egui::Frame::new()
            .stroke(Stroke::new(1.0, p.border))
            .corner_radius(Radius::MD)
            .show(ui, |ui| {
                ui.set_width(width - 2.0);
                ui.spacing_mut().item_spacing.y = 0.0;

                // Header with the tri-state "all" box.
                let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), Sense::click());
                ui.painter().rect_filled(rect, 0.0, p.panel_bg);
                let on = selectable.iter().filter(|&&i| self.rows[i].on).count();
                let state = if selectable.is_empty() || on == 0 {
                    Some(false)
                } else if on == selectable.len() {
                    Some(true)
                } else {
                    None
                };
                let box_rect = Rect::from_center_size(pos2(rect.left() + 14.0, rect.center().y), vec2(CHECK, CHECK));
                paint_check(ui, box_rect, state, !selectable.is_empty(), p);
                let font = FontId::proportional(TextSize::SM);
                ui.painter().text(pos2(rect.left() + 32.0, rect.center().y), Align2::LEFT_CENTER, "File", font.clone(), p.text_dim);
                ui.painter().text(pos2(rect.right() - 12.0 - BADGE_W - 6.0, rect.center().y), Align2::RIGHT_CENTER, "Staged", font.clone(), p.text_dim);
                ui.painter().text(pos2(rect.right() - 12.0, rect.center().y), Align2::RIGHT_CENTER, "Unstaged", font, p.text_dim);
                if resp.pointer().clicked() && !selectable.is_empty() {
                    let target = state != Some(true);
                    for &i in &selectable {
                        self.rows[i].on = target;
                    }
                }
                ui.separator();

                if visible.is_empty() {
                    ui.add_space(Space::MD);
                    ui.vertical_centered(|ui| ui.colored_label(p.text_dim, "No files match."));
                    ui.add_space(Space::MD);
                    return;
                }
                let shift = ui.input(|i| i.modifiers.shift);
                let mut clicked: Option<usize> = None;
                egui::ScrollArea::vertical().max_height(ROW_H * 11.0).auto_shrink([false, true]).show_rows(
                    ui,
                    ROW_H,
                    visible.len(),
                    |ui, range| {
                        for pos in range {
                            let i = visible[pos];
                            let enabled = self.in_scope(&self.rows[i]);
                            let row = &self.rows[i];
                            let sense = if enabled { Sense::click() } else { Sense::hover() };
                            let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), sense);
                            if enabled && resp.hovered() {
                                ui.painter().rect_filled(rect, 0.0, p.hover);
                            } else if row.on && enabled {
                                ui.painter().rect_filled(rect, 0.0, p.selected.gamma_multiply(0.5));
                            }
                            let cy = rect.center().y;
                            let box_rect = Rect::from_center_size(pos2(rect.left() + 14.0, cy), vec2(CHECK, CHECK));
                            paint_check(ui, box_rect, Some(row.on && enabled), enabled, p);
                            let text_color = if enabled { p.text } else { p.text_dim.gamma_multiply(0.6) };
                            let (dir, name) = widgets::split_path(&row.path);
                            let font = FontId::proportional(TextSize::MD);
                            let name_pos = pos2(rect.left() + 32.0, cy);
                            let galley = ui.painter().layout_no_wrap(name.to_owned(), font.clone(), text_color);
                            let name_w = galley.size().x;
                            ui.painter().galley(pos2(name_pos.x, cy - galley.size().y / 2.0), galley, text_color);
                            let right = rect.right() - 12.0 - BADGE_W - 6.0 - BADGE_W - 12.0;
                            if !dir.is_empty() && name_pos.x + name_w + 10.0 < right {
                                let dir_font = FontId::proportional(TextSize::SM);
                                let galley = ui.painter().layout(
                                    dir.to_owned(),
                                    dir_font,
                                    p.text_dim,
                                    right - (name_pos.x + name_w + 10.0),
                                );
                                let pos = pos2(name_pos.x + name_w + 10.0, cy - galley.size().y / 2.0);
                                ui.painter().with_clip_rect(Rect::from_min_max(pos2(pos.x, rect.top()), pos2(right, rect.bottom()))).galley(pos, galley, p.text_dim);
                            }
                            let letter_font = FontId::monospace(TextSize::SM);
                            let badge = |x: f32, kind: Option<ChangeKind>| {
                                let Some(kind) = kind else { return };
                                let color = if enabled { widgets::kind_color(p, kind) } else { p.text_dim.gamma_multiply(0.6) };
                                let label = if kind == ChangeKind::Untracked { "U" } else { kind.letter() };
                                ui.painter().text(pos2(x, cy), Align2::CENTER_CENTER, label, letter_font.clone(), color);
                            };
                            badge(rect.right() - 12.0 - BADGE_W - 6.0 - BADGE_W / 2.0 + 14.0, row.staged);
                            badge(rect.right() - 12.0 - BADGE_W / 2.0 + 10.0, row.unstaged);
                            let tip = match &row.old_path {
                                Some(old) => format!("{old} → {}", row.path),
                                None => row.path.clone(),
                            };
                            if resp.on_hover_text(tip).pointer().clicked() {
                                clicked = Some(i);
                            }
                        }
                    },
                );
                if let Some(i) = clicked {
                    let value = !self.rows[i].on;
                    let range = match self.anchor.filter(|_| shift) {
                        Some(a) => {
                            let (lo, hi) = (a.min(i), a.max(i));
                            let from = visible.iter().position(|&v| v >= lo);
                            let to = visible.iter().rposition(|&v| v <= hi);
                            match (from, to) {
                                (Some(f), Some(t)) if f <= t => visible[f..=t].to_vec(),
                                _ => vec![i],
                            }
                        }
                        None => vec![i],
                    };
                    for j in range {
                        if self.in_scope(&self.rows[j]) {
                            self.rows[j].on = value;
                        }
                    }
                    self.anchor = Some(i);
                }
            });
    }
}

/// Check box without a widget, so a whole table row can be the click target.
/// `None` is the "some" state.
fn paint_check(ui: &egui::Ui, rect: Rect, state: Option<bool>, enabled: bool, p: &Palette) {
    let painter = ui.painter();
    let filled = state != Some(false) && enabled;
    let (fill, line) = if filled { (p.accent_fill, p.accent_fill) } else { (p.bg, p.text_dim) };
    painter.rect_filled(rect, 3.0, fill);
    if !filled {
        painter.rect_stroke(rect, 3.0, Stroke::new(1.0, line.gamma_multiply(if enabled { 1.0 } else { 0.5 })), StrokeKind::Inside);
    }
    let stroke = Stroke::new(1.6, p.accent_text);
    let c = rect.center();
    match state {
        Some(true) if enabled => {
            painter.line_segment([pos2(c.x - 3.5, c.y), pos2(c.x - 1.0, c.y + 2.8)], stroke);
            painter.line_segment([pos2(c.x - 1.0, c.y + 2.8), pos2(c.x + 4.0, c.y - 3.0)], stroke);
        }
        None => {
            painter.line_segment([pos2(c.x - 3.5, c.y), pos2(c.x + 3.5, c.y)], stroke);
        }
        _ => {}
    }
}
