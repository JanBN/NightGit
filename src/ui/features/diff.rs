//! The diff tool: unified or side by side, syntax and word highlighting,
//! staging / unstaging / discarding of hunks and lines.
use super::common::{self, Confirm, Events, Task};
use super::diffdoc::{self, Cell, LineId, Row};
use super::highlight::{self, Spans};
use super::{BlameView, ConflictEditor, Feature, FeatureEvent, HistoryView, code};
use crate::git::{self, DiffSource, FilePatch, HunkSelection, LineKind, PatchAction};
use crate::model::{ChangeKind, FileChange};
use crate::theme::Palette;
use crate::ui::fonts::semibold;
use crate::ui::widgets;
use egui::{FontId, Key, Modifiers, Rect, RichText, Sense, UiBuilder, pos2, vec2};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::ops::Range;
use std::path::{Path, PathBuf};

/// Bigger files are only loaded on request.
const LARGE_FILE: u64 = 4_000_000;

#[derive(Clone)]
pub(super) enum Mode {
    Working { staged: bool },
    Readonly(DiffSource),
}

pub(super) struct Loaded {
    pub patch: FilePatch,
    pub old_lines: Vec<String>,
    pub new_lines: Vec<String>,
    marks: HashMap<LineId, Vec<Range<usize>>>,
    /// Sizes of both sides of a binary file.
    pub binary: Option<(Option<usize>, Option<usize>)>,
    /// Why single lines cannot be staged although this is a working diff.
    pub note: Option<String>,
    pub conflicted: bool,
    pub too_large: Option<u64>,
    added: usize,
    removed: usize,
    columns: usize,
    /// Some lines differ only in their line ending.
    eol_changes: bool,
}

impl Loaded {
    fn empty() -> Self {
        Loaded {
            patch: git::parse_diff(""),
            old_lines: Vec::new(),
            new_lines: Vec::new(),
            marks: HashMap::new(),
            binary: None,
            note: None,
            conflicted: false,
            too_large: None,
            added: 0,
            removed: 0,
            columns: 0,
            eol_changes: false,
        }
    }

    fn finish(mut self) -> Self {
        for hunk in &self.patch.hunks {
            for line in &hunk.lines {
                self.added += (line.kind == LineKind::Added) as usize;
                self.removed += (line.kind == LineKind::Removed) as usize;
                self.columns = self.columns.max(code::columns(&line.text));
            }
            self.eol_changes |= hunk.lines.windows(2).any(|w| {
                w[0].kind == LineKind::Removed
                    && w[1].kind == LineKind::Added
                    && w[0].text != w[1].text
                    && w[0].text.trim_end_matches('\r') == w[1].text.trim_end_matches('\r')
            });
        }
        for line in &self.new_lines {
            self.columns = self.columns.max(code::columns(line));
        }
        self.marks = diffdoc::word_marks(&self.patch);
        self
    }

    /// Lines that describe a change without hunks (rename, mode, ...).
    fn header_notes(&self) -> String {
        let wanted = ["rename ", "copy ", "old mode", "new mode", "new file", "deleted file"];
        self.patch
            .header
            .iter()
            .filter(|l| {
                wanted.iter().any(|w| l.starts_with(w)) || l.ends_with("is a nested repository.")
            })
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn text(&self, cell: Cell) -> &str {
        match cell.id {
            Some((h, l)) => &self.patch.hunks[h].lines[l].text,
            None => cell
                .new
                .and_then(|n| self.new_lines.get(n as usize - 1))
                .map_or("", String::as_str),
        }
    }
}

/// Everything the view needs, gathered on a worker thread.
pub(super) fn load(
    repo: &Path,
    change: &FileChange,
    mode: &Mode,
    force: bool,
) -> git::GitResult<Loaded> {
    let mut doc = Loaded::empty();
    let source = match mode {
        Mode::Working { staged: true } => DiffSource::Staged,
        Mode::Working { staged: false } => DiffSource::WorkTree,
        Mode::Readonly(source) => source.clone(),
    };
    if matches!(mode, Mode::Working { .. }) && change.kind == ChangeKind::Conflicted {
        doc.conflicted = true;
        return Ok(doc);
    }
    let on_disk = repo.join(&change.path);
    let working = matches!(source, DiffSource::WorkTree | DiffSource::Staged);
    if !force
        && working
        && let Ok(meta) = std::fs::metadata(&on_disk)
        && meta.is_file()
        && meta.len() > LARGE_FILE
    {
        doc.too_large = Some(meta.len());
        return Ok(doc);
    }
    let contents = if working && on_disk.is_dir() {
        git::FileContents::default()
    } else {
        git::file_contents(repo, change, &source)?
    };
    let size = |d: &Option<Vec<u8>>| d.as_ref().map(Vec::len);
    if contents.binary {
        doc.binary = Some((size(&contents.old), size(&contents.new)));
        return Ok(doc);
    }
    let total = size(&contents.old).unwrap_or(0).max(size(&contents.new).unwrap_or(0)) as u64;
    if !force && total > LARGE_FILE {
        doc.too_large = Some(total);
        return Ok(doc);
    }
    doc.old_lines = contents.old.as_deref().map(code::lines).unwrap_or_default();
    doc.new_lines = contents.new.as_deref().map(code::lines).unwrap_or_default();

    doc.patch = match mode {
        Mode::Working { staged } => match git::file_patch(repo, change, *staged) {
            Ok(patch) => patch,
            // Not UTF-8 and the like: still show it, only without line actions.
            Err(reason) => {
                let text = git::diff_file(repo, change, *staged).map_err(|_| reason.clone())?;
                doc.note = Some(reason);
                git::parse_diff(&text)
            }
        },
        Mode::Readonly(source) => {
            let text = match source {
                DiffSource::WorkTree => git::diff_file(repo, change, false)?,
                DiffSource::Staged => git::diff_file(repo, change, true)?,
                DiffSource::Commit(hash) if change.kind == ChangeKind::Untracked => {
                    git::stash_diff(repo, hash, change)?
                }
                DiffSource::Commit(hash) => git::commit_diff(repo, hash, &change.path)?,
                DiffSource::Range(from, to) => git::compare_diff(repo, from, to, false, change)?,
            };
            git::parse_diff(&text)
        }
    };
    Ok(doc.finish())
}

#[derive(Clone)]
enum Action {
    Lines(PatchAction, Vec<HunkSelection>),
    StageFile,
    UnstageFile,
    DiscardFile,
}

type Colors = (bool, Option<Vec<Spans>>, Option<Vec<Spans>>);

pub struct DiffTool {
    repo: PathBuf,
    change: FileChange,
    mode: Mode,
    ctx: egui::Context,
    /// Shown inside another view: no close button, no Escape.
    embedded: bool,
    load: Task<Loaded>,
    doc: Option<Result<Loaded, String>>,
    colors: Option<Colors>,
    coloring: Task<Colors>,
    action: Task<()>,
    rows: Vec<Row>,
    changes: Vec<usize>,
    current: Option<usize>,
    split: bool,
    full: bool,
    expanded: HashSet<usize>,
    selection: BTreeSet<LineId>,
    /// Selection kept while extending by dragging.
    base: BTreeSet<LineId>,
    anchor: usize,
    scroll_to: Option<usize>,
    offset_x: f32,
    force_large: bool,
    /// The repository changed while a load was running.
    again: bool,
    confirm: Option<Confirm<Action>>,
    events: Events,
}

fn pref(ctx: &egui::Context, name: &str) -> bool {
    ctx.data(|d| d.get_temp(egui::Id::unique(name))).unwrap_or(false)
}

fn set_pref(ctx: &egui::Context, name: &str, value: bool) {
    ctx.data_mut(|d| d.insert_temp(egui::Id::unique(name), value));
}

impl DiffTool {
    /// Working tree or index diff with hunk / line stage, unstage and discard.
    pub fn working(repo: PathBuf, change: FileChange, staged: bool, ctx: &egui::Context) -> Self {
        Self::create(repo, change, Mode::Working { staged }, ctx)
    }

    /// Read-only diff of a commit, range or stash.
    pub fn readonly(
        repo: PathBuf,
        change: FileChange,
        source: git::DiffSource,
        ctx: &egui::Context,
    ) -> Self {
        Self::create(repo, change, Mode::Readonly(source), ctx)
    }

    fn create(repo: PathBuf, change: FileChange, mode: Mode, ctx: &egui::Context) -> Self {
        let mut tool = Self {
            repo,
            change,
            mode,
            ctx: ctx.clone(),
            embedded: false,
            load: Task::default(),
            doc: None,
            colors: None,
            coloring: Task::default(),
            action: Task::default(),
            rows: Vec::new(),
            changes: Vec::new(),
            current: None,
            split: pref(ctx, "diff-split"),
            full: pref(ctx, "diff-full"),
            expanded: HashSet::new(),
            selection: BTreeSet::new(),
            base: BTreeSet::new(),
            anchor: 0,
            scroll_to: None,
            offset_x: 0.0,
            force_large: false,
            again: false,
            confirm: None,
            events: Events::default(),
        };
        tool.reload();
        tool
    }

    pub(super) fn embedded(mut self) -> Self {
        self.embedded = true;
        self
    }

    fn reload(&mut self) {
        let (repo, change, mode, force) =
            (self.repo.clone(), self.change.clone(), self.mode.clone(), self.force_large);
        self.load.start(&self.ctx, move || load(&repo, &change, &mode, force));
    }

    fn rebuild(&mut self) {
        let Some(Ok(doc)) = &self.doc else {
            self.rows.clear();
            self.changes.clear();
            return;
        };
        let new_len = doc.new_lines.len() as u32;
        self.rows = diffdoc::build_rows(&doc.patch, new_len, self.split, self.full, &self.expanded);
        self.changes = diffdoc::changes(&self.rows);
        if self.current.is_some_and(|c| c >= self.changes.len()) {
            self.current = None;
        }
    }

    fn colorize(&mut self, dark: bool) {
        let Some(Ok(doc)) = &self.doc else { return };
        let path = self.change.path.clone();
        let old_path = self.change.old_path.clone().unwrap_or_else(|| path.clone());
        let (old, new) = (doc.old_lines.clone(), doc.new_lines.clone());
        self.coloring.start(&self.ctx, move || {
            Ok((
                dark,
                highlight::highlight(&old_path, &old, dark),
                highlight::highlight(&path, &new, dark),
            ))
        });
    }

    fn poll(&mut self) {
        if let Some(result) = self.load.poll() {
            let same = matches!(
                (&self.doc, &result),
                (Some(Ok(a)), Ok(b)) if a.patch.hunks.len() == b.patch.hunks.len()
                    && a.patch.hunks.iter().zip(&b.patch.hunks).all(|(x, y)| x.lines == y.lines
                        && x.new_start == y.new_start && x.old_start == y.old_start)
            );
            if !same {
                self.selection.clear();
                self.expanded.clear();
                self.confirm = None;
            }
            let same_text = matches!(
                (&self.doc, &result),
                (Some(Ok(a)), Ok(b)) if a.old_lines == b.old_lines && a.new_lines == b.new_lines
            );
            self.doc = Some(result);
            self.rebuild();
            // Keep the colors when only the repository state changed.
            if !same_text || self.colors.is_none() {
                self.colors = None;
                let dark = self.ctx.global_style().visuals.dark_mode;
                self.colorize(dark);
            }
            if std::mem::take(&mut self.again) {
                self.reload();
            }
        }
        if let Some(Ok(colors)) = self.coloring.poll() {
            self.colors = Some(colors);
        }
        if let Some(result) = self.action.poll() {
            if let Err(e) = result {
                self.events.error(e);
            }
            self.events.push(FeatureEvent::Changed);
            self.selection.clear();
            self.reload();
        }
    }

    fn run(&mut self, action: Action) {
        let repo = self.repo.clone();
        let change = self.change.clone();
        let Some(Ok(doc)) = &self.doc else { return };
        let patch = doc.patch.clone();
        self.action.start(&self.ctx, move || {
            let paths: Vec<String> =
                change.old_path.iter().chain([&change.path]).cloned().collect();
            match action {
                Action::Lines(action, selection) => {
                    git::apply_selection(&repo, &patch, &selection, action)
                }
                Action::StageFile => git::stage(&repo, &paths),
                Action::UnstageFile => git::unstage(&repo, std::slice::from_ref(&change.path)),
                Action::DiscardFile => git::discard(&repo, std::slice::from_ref(&change)),
            }
        });
    }

    /// Discarding asks first; everything else runs immediately.
    fn request(&mut self, action: Action) {
        let path = &self.change.path;
        let (title, body) = match &action {
            Action::Lines(PatchAction::Discard, selection) => {
                let untracked = if self.change.kind == ChangeKind::Untracked {
                    " The file is not tracked: discarding all of it deletes it."
                } else {
                    ""
                };
                let what = match selection.as_slice() {
                    [one] if one.lines.is_none() => "this hunk".to_string(),
                    _ => {
                        let lines = selection.iter().filter_map(|s| s.lines.as_ref());
                        format!("{} selected line(s)", lines.map(Vec::len).sum::<usize>())
                    }
                };
                (
                    format!("Discard {what}?"),
                    format!("The change is removed from {path}. This cannot be undone.{untracked}"),
                )
            }
            Action::DiscardFile => (
                "Discard all changes in this file?".to_string(),
                if self.change.kind == ChangeKind::Untracked {
                    format!("{path} is not tracked and will be deleted permanently.")
                } else {
                    format!("{path} goes back to the last staged version. This cannot be undone.")
                },
            ),
            _ => return self.run(action),
        };
        self.confirm =
            Some(Confirm { title, body, button: "Discard".into(), destructive: true, action });
    }

    fn jump(&mut self, forward: bool) {
        self.current = diffdoc::step_change(self.changes.len(), self.current, forward);
        self.scroll_to = self.current.map(|c| self.changes[c]);
    }

    fn ids_in(&self, from: usize, to: usize) -> impl Iterator<Item = LineId> + '_ {
        let (from, to) = (from.min(to), from.max(to).min(self.rows.len().saturating_sub(1)));
        self.rows.get(from..=to).into_iter().flatten().flat_map(|r| r.cells()).filter_map(|c| c.id)
    }

    fn keys(&mut self, ctx: &egui::Context) {
        if self.confirm.is_some() || !common::keys_free(ctx) {
            return;
        }
        // Shift first: a plain F7 pattern would match it as well.
        if ctx.input_mut(|i| i.consume_key(Modifiers::SHIFT, Key::F7)) {
            self.jump(false);
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::F7)) {
            self.jump(true);
        }
        let copy = ctx.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Copy)));
        if copy
            && !self.selection.is_empty()
            && let Some(Ok(doc)) = &self.doc
        {
            let text: Vec<&str> = self
                .selection
                .iter()
                .map(|&(h, l)| doc.patch.hunks[h].lines[l].text.trim_end_matches('\r'))
                .collect();
            ctx.copy_text(text.join("\n"));
        }
        if !self.selection.is_empty() {
            if common::escape(ctx) {
                self.selection.clear();
            }
        } else if !self.embedded && common::escape(ctx) {
            self.events.push(FeatureEvent::Close);
        }
    }

    fn header(&mut self, ui: &mut egui::Ui) {
        let p = Palette::of(ui);
        let (dir, name) = widgets::split_path(&self.change.path);
        let source = match &self.mode {
            Mode::Working { staged: true } => "Staged changes".to_string(),
            Mode::Working { staged: false } => "Working tree".to_string(),
            Mode::Readonly(DiffSource::Commit(hash)) => format!("Commit {}", common::short(hash)),
            Mode::Readonly(DiffSource::Range(a, b)) => {
                format!("{} → {}", common::short(a), common::short(b))
            }
            Mode::Readonly(_) => "Read only".to_string(),
        };
        let mut context = if dir.is_empty() { source } else { format!("{dir}   ·   {source}") };
        if let Some(old) = &self.change.old_path {
            context = format!("{context}   ·   renamed from {old}");
        }
        let busy = self.action.running() || self.load.running();
        let stats = match &self.doc {
            Some(Ok(d)) => (d.added, d.removed),
            _ => (0, 0),
        };
        let mut jump = None;
        let mut action = None;
        let mut open = None;
        let mut view_changed = false;
        let (mut split, mut full) = (self.split, self.full);
        let close = common::header(ui, name, &context, !self.embedded, |ui| {
            if !self.embedded {
                if ui.button("Blame").clicked() {
                    open = Some(false);
                }
                if ui.button("History").clicked() {
                    open = Some(true);
                }
            }
            if let Mode::Working { staged } = self.mode
                && self.change.kind != ChangeKind::Conflicted
            {
                ui.separator();
                if staged {
                    if common::button(ui, !busy, "Unstage file").clicked() {
                        action = Some(Action::UnstageFile);
                    }
                } else {
                    if common::primary(ui, !busy, "Stage file").clicked() {
                        action = Some(Action::StageFile);
                    }
                    if common::button(ui, !busy, "Discard file").clicked() {
                        action = Some(Action::DiscardFile);
                    }
                }
            }
            if busy {
                ui.spinner();
            }
        });
        // Second row: how to look at it and moving between changes.
        egui::Frame::new()
            .fill(p.panel_bg)
            .inner_margin(egui::Margin::symmetric(12, 3))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    view_changed |=
                        common::segmented(ui, &mut split, ["Unified", "Side by side"]);
                    view_changed |= ui
                        .toggle_value(&mut full, "Full file")
                        .on_hover_text("Show all unchanged lines")
                        .changed();
                    ui.separator();
                    let some = !self.changes.is_empty();
                    let prev = common::button(ui, some, "Prev");
                    if prev.on_hover_text("Previous change (Shift+F7)").clicked() {
                        jump = Some(false);
                    }
                    let next = common::button(ui, some, "Next");
                    if next.on_hover_text("Next change (F7)").clicked() {
                        jump = Some(true);
                    }
                    if let Some(c) = self.current {
                        let position = format!("{}/{}", c + 1, self.changes.len());
                        ui.label(RichText::new(position).color(p.text_dim));
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(RichText::new(format!("−{}", stats.1)).color(p.deleted));
                        ui.label(RichText::new(format!("+{}", stats.0)).color(p.added));
                    });
                });
            });
        common::separator(ui);
        if view_changed {
            (self.split, self.full) = (split, full);
            set_pref(ui.ctx(), "diff-split", split);
            set_pref(ui.ctx(), "diff-full", full);
            if !full {
                self.expanded.clear();
            }
            self.current = None;
            self.rebuild();
        }
        if let Some(forward) = jump {
            self.jump(forward);
        }
        if let Some(action) = action {
            self.request(action);
        }
        if let Some(history) = open {
            let (repo, path) = (self.repo.clone(), self.change.path.clone());
            let rev = match &self.mode {
                Mode::Readonly(DiffSource::Commit(hash)) => Some(hash.clone()),
                Mode::Readonly(DiffSource::Range(_, to)) => Some(to.clone()),
                _ => None,
            };
            let view: Box<dyn Feature> = if history {
                Box::new(HistoryView::new(repo, path, &self.ctx))
            } else {
                Box::new(BlameView::new(repo, path, rev, &self.ctx))
            };
            self.events.push(FeatureEvent::Open(view));
        }
        if close {
            self.events.push(FeatureEvent::Close);
        }
    }

    fn selection_bar(&mut self, ui: &mut egui::Ui) {
        let Mode::Working { staged } = self.mode else { return };
        let Some(Ok(doc)) = &self.doc else { return };
        if doc.note.is_some() {
            return;
        }
        let selection = diffdoc::hunk_selection(&doc.patch, &self.selection);
        let count: usize = selection.iter().filter_map(|s| s.lines.as_ref()).map(Vec::len).sum();
        if count == 0 {
            return;
        }
        let p = Palette::of(ui);
        let busy = self.action.running() || self.load.running();
        let mut action = None;
        let mut clear = false;
        common::banner(ui, p.accent, |ui| {
            let text = format!("{count} changed line(s) selected");
            ui.label(RichText::new(text).font(semibold(13.0)));
            if staged {
                if common::primary(ui, !busy, "Unstage lines").clicked() {
                    action = Some(PatchAction::Unstage);
                }
            } else {
                if common::primary(ui, !busy, "Stage lines").clicked() {
                    action = Some(PatchAction::Stage);
                }
                if common::button(ui, !busy, "Discard lines").clicked() {
                    action = Some(PatchAction::Discard);
                }
            }
            clear = ui.button("Clear").clicked();
        });
        if let Some(action) = action {
            self.request(Action::Lines(action, selection));
        }
        if clear {
            self.selection.clear();
        }
    }

    fn body(&mut self, ui: &mut egui::Ui) {
        let p = Palette::of(ui);
        let doc = match &self.doc {
            None => return common::loading(ui),
            Some(Err(e)) => return widgets::empty_state(ui, "Could not load the diff", e),
            Some(Ok(doc)) => doc,
        };
        if doc.conflicted {
            let text = "Resolve it in the conflict editor.";
            let open = ui
                .vertical_centered(|ui| {
                    ui.add_space(80.0);
                    ui.label(RichText::new("This file is in conflict").font(semibold(16.0)));
                    ui.label(RichText::new(text).color(p.text_dim));
                    common::primary(ui, true, "Open conflict editor").clicked()
                })
                .inner;
            if open {
                let editor = ConflictEditor::new(
                    self.repo.clone(),
                    Some(self.change.path.clone()),
                    &self.ctx,
                );
                self.events.push(FeatureEvent::Open(Box::new(editor)));
            }
            return;
        }
        if let Some(size) = doc.too_large {
            let text = format!("{:.1} MB. Loading it may take a while.", size as f64 / 1e6);
            let load = ui
                .vertical_centered(|ui| {
                    ui.add_space(80.0);
                    ui.label(RichText::new("Large file").font(semibold(16.0)));
                    ui.label(RichText::new(text).color(p.text_dim));
                    ui.button("Load anyway").clicked()
                })
                .inner;
            if load {
                self.force_large = true;
                self.doc = None;
                self.reload();
            }
            return;
        }
        if let Some((old, new)) = doc.binary {
            let size = |s: Option<usize>| s.map_or("none".to_string(), |n| format!("{n} bytes"));
            let text = format!("Before: {}   After: {}", size(old), size(new));
            return widgets::empty_state(ui, "Binary file", &text);
        }
        if doc.patch.hunks.is_empty() {
            let notes = doc.header_notes();
            let text = if notes.is_empty() { "There is nothing to compare." } else { &notes };
            return widgets::empty_state(ui, "No textual changes", text);
        }
        if let Some(note) = &doc.note {
            common::banner(ui, p.modified, |ui| {
                ui.label(format!("{note} Single lines cannot be staged."));
            });
        }

        let cw = code::char_width(ui);
        let gutter = cw * 6.0 + 8.0;
        let width = ui.available_width();
        let text_width = if self.split {
            width / 2.0 - gutter - 8.0
        } else {
            width - 2.0 * gutter - 24.0
        };
        let max_x = doc.columns as f32 * cw + 40.0 - text_width;
        let area_rect = ui.available_rect_before_wrap();
        code::scroll_x(ui, area_rect, &mut self.offset_x, max_x);

        let height = ui.available_height() - if max_x > 0.0 { 10.0 } else { 0.0 };
        let mut area = egui::ScrollArea::vertical()
            .id_salt(("feature-diff", &self.change.path))
            .max_height(height)
            .auto_shrink([false, false]);
        if let Some(row) = self.scroll_to.take() {
            area = area.vertical_scroll_offset((row as f32 * code::ROW - height / 3.0).max(0.0));
        }

        let staged = match self.mode {
            Mode::Working { staged } if doc.note.is_none() => Some(staged),
            _ => None,
        };
        let busy = self.action.running() || self.load.running();
        let mut clicked_action: Option<(PatchAction, usize)> = None;
        let mut expand = None;
        let mut pointer = None;
        let rows = &self.rows;
        let current = self.current.map(|c| self.changes[c]);
        area.show_viewport(ui, |ui, viewport| {
            let total = rows.len() as f32 * code::ROW;
            ui.set_height(total);
            ui.set_width(width);
            let origin = ui.max_rect().min;
            let content = Rect::from_min_size(origin, vec2(width, total));
            let response = ui.interact(content, ui.scope_id().with("lines"), Sense::click_and_drag());
            if let Some(pos) = response.interact_pointer_pos() {
                let row = ((pos.y - origin.y) / code::ROW).max(0.0) as usize;
                let modifiers = ui.input(|i| i.modifiers);
                pointer = Some((
                    row,
                    response.drag_started(),
                    response.dragged(),
                    response.clicked(),
                    modifiers,
                ));
                // Keep selecting when the pointer leaves the visible part.
                if response.dragged() {
                    let clip = ui.clip_rect();
                    if pos.y < clip.top() {
                        ui.scroll_with_delta(vec2(0.0, code::ROW));
                    } else if pos.y > clip.bottom() {
                        ui.scroll_with_delta(vec2(0.0, -code::ROW));
                    }
                }
            }
            let first = (viewport.min.y / code::ROW).max(0.0) as usize;
            let last = ((viewport.max.y / code::ROW).ceil() as usize).min(rows.len());
            for i in first..last {
                let rect = Rect::from_min_size(
                    pos2(origin.x, origin.y + i as f32 * code::ROW),
                    vec2(width, code::ROW),
                );
                match &rows[i] {
                    Row::Hunk(h) => {
                        let h = *h;
                        ui.painter().rect_filled(rect, 0.0, p.accent.gamma_multiply(0.09));
                        ui.painter().with_clip_rect(rect.intersect(ui.clip_rect())).text(
                            pos2(rect.left() + 10.0, rect.center().y),
                            egui::Align2::LEFT_CENTER,
                            &doc.patch.hunks[h].title,
                            FontId::monospace(11.5),
                            p.accent,
                        );
                        let Some(staged) = staged else { continue };
                        let buttons = Rect::from_min_max(
                            pos2(rect.right() - 260.0, rect.top()),
                            pos2(rect.right() - 12.0, rect.bottom()),
                        );
                        let builder = UiBuilder::new()
                            .id_salt(("hunk", h))
                            .max_rect(buttons)
                            .layout(egui::Layout::right_to_left(egui::Align::Center));
                        let mut ui = ui.new_child(builder);
                        ui.spacing_mut().button_padding = vec2(8.0, 0.0);
                        ui.spacing_mut().interact_size.y = code::ROW - 2.0;
                        let small = |t: &str| egui::Button::new(RichText::new(t).size(11.5));
                        if staged {
                            if ui.add_enabled(!busy, small("Unstage hunk")).clicked() {
                                clicked_action = Some((PatchAction::Unstage, h));
                            }
                        } else {
                            if ui.add_enabled(!busy, small("Stage hunk")).clicked() {
                                clicked_action = Some((PatchAction::Stage, h));
                            }
                            if ui.add_enabled(!busy, small("Discard hunk")).clicked() {
                                clicked_action = Some((PatchAction::Discard, h));
                            }
                        }
                    }
                    Row::Gap { index, count } => {
                        let hovered = ui.rect_contains_pointer(rect);
                        let fill = if hovered { p.hover } else { p.sidebar_bg };
                        ui.painter().rect_filled(rect, 0.0, fill);
                        ui.painter().text(
                            rect.center(),
                            egui::Align2::CENTER_CENTER,
                            format!("···  {count} unchanged lines  ···"),
                            FontId::proportional(11.5),
                            p.text_dim,
                        );
                        if response.clicked()
                            && response.interact_pointer_pos().is_some_and(|q| rect.contains(q))
                        {
                            expand = Some(*index);
                        }
                    }
                    Row::Unified(cell) => self.paint_unified(ui, doc, rect, *cell, gutter),
                    Row::Split(left, right) => {
                        let half = (width / 2.0).floor();
                        let (a, b) = rect.split_left_right_at_x(rect.left() + half);
                        self.paint_side(ui, doc, a, *left, true, gutter);
                        self.paint_side(ui, doc, b, *right, false, gutter);
                        let line = egui::Stroke::new(1.0, p.border);
                        ui.painter().vline(b.left(), rect.y_range(), line);
                    }
                }
                if current == Some(i) {
                    let bar = Rect::from_min_size(rect.min, vec2(3.0, rect.height()));
                    ui.painter().rect_filled(bar, 0.0, p.accent);
                }
            }
        });
        code::scrollbar_x(ui, &mut self.offset_x, max_x, text_width);

        if let Some((row, started, dragged, clicked, modifiers)) = pointer
            && row < self.rows.len()
        {
            if started {
                if !modifiers.shift {
                    self.anchor = row;
                }
                self.base =
                    if modifiers.command { self.selection.clone() } else { BTreeSet::new() };
            }
            if started || dragged {
                let mut next = self.base.clone();
                next.extend(self.ids_in(self.anchor, row));
                self.selection = next;
            } else if clicked {
                let ids: BTreeSet<LineId> = self.ids_in(row, row).collect();
                if modifiers.shift {
                    self.selection = self.ids_in(self.anchor, row).collect();
                } else if modifiers.command {
                    if ids.iter().all(|id| self.selection.contains(id)) {
                        self.selection.retain(|id| !ids.contains(id));
                    } else {
                        self.selection.extend(ids);
                    }
                    self.anchor = row;
                } else {
                    self.selection = if self.selection == ids { BTreeSet::new() } else { ids };
                    self.anchor = row;
                }
            }
        }
        if let Some(index) = expand {
            self.expanded.insert(index);
            self.rebuild();
        }
        if let Some((action, hunk)) = clicked_action {
            self.request(Action::Lines(action, vec![HunkSelection { hunk, lines: None }]));
        }
    }

    /// Syntax colors of a line, if they were made from exactly this text.
    fn spans<'a>(&'a self, doc: &Loaded, cell: Cell, old_side: bool) -> Option<&'a Spans> {
        let (_, old, new) = self.colors.as_ref()?;
        let use_old = cell.kind == LineKind::Removed || (old_side && cell.kind != LineKind::Context);
        let (colors, lines, number) = if use_old {
            (old, &doc.old_lines, cell.old)
        } else {
            (new, &doc.new_lines, cell.new)
        };
        let index = (number? as usize).checked_sub(1)?;
        let same = lines.get(index)?.trim_end_matches('\r') == doc.text(cell).trim_end_matches('\r');
        colors.as_ref()?.get(index).filter(|_| same)
    }

    /// Text and tag of one line inside `area`.
    fn paint_code(&self, ui: &egui::Ui, doc: &Loaded, cell: Cell, old_side: bool, area: Rect) {
        let p = Palette::of(ui);
        let tint = match cell.kind {
            LineKind::Added => p.added,
            LineKind::Removed => p.deleted,
            LineKind::Context => p.text,
        };
        let marks = cell.id.and_then(|id| doc.marks.get(&id)).map_or(&[][..], Vec::as_slice);
        let text = doc.text(cell);
        let colors = self.spans(doc, cell, old_side);
        let job = code::line_job(text, colors, marks, tint.gamma_multiply(0.32), p.text);
        code::paint(ui, area, self.offset_x, job);
        let line = cell.id.map(|(h, l)| &doc.patch.hunks[h].lines[l]);
        let tag = match line {
            Some(l) if l.no_eol => Some("no newline at end"),
            Some(l) if doc.eol_changes && l.kind != LineKind::Context => {
                Some(if text.ends_with('\r') { "CRLF" } else { "LF" })
            }
            _ => None,
        };
        if let Some(tag) = tag {
            ui.painter().with_clip_rect(area.intersect(ui.clip_rect())).text(
                pos2(area.right() - 6.0, area.center().y),
                egui::Align2::RIGHT_CENTER,
                tag,
                FontId::proportional(10.5),
                p.text_dim,
            );
        }
    }

    fn row_background(&self, ui: &egui::Ui, rect: Rect, cell: Cell) {
        let p = Palette::of(ui);
        let fill = match cell.kind {
            LineKind::Added => p.added.gamma_multiply(0.13),
            LineKind::Removed => p.deleted.gamma_multiply(0.13),
            LineKind::Context => egui::Color32::TRANSPARENT,
        };
        ui.painter().rect_filled(rect, 0.0, fill);
        if cell.id.is_some_and(|id| self.selection.contains(&id)) {
            ui.painter().rect_filled(rect, 0.0, p.accent.gamma_multiply(0.22));
            let bar = Rect::from_min_size(rect.min, vec2(3.0, rect.height()));
            ui.painter().rect_filled(bar, 0.0, p.accent);
        }
    }

    fn paint_unified(&self, ui: &egui::Ui, doc: &Loaded, rect: Rect, cell: Cell, gutter: f32) {
        let p = Palette::of(ui);
        self.row_background(ui, rect, cell);
        let y = rect.center().y;
        if let Some(n) = cell.old {
            code::number(ui, pos2(rect.left() + gutter - 4.0, y), n);
        }
        if let Some(n) = cell.new {
            code::number(ui, pos2(rect.left() + 2.0 * gutter - 4.0, y), n);
        }
        let sign = match cell.kind {
            LineKind::Added => Some(("+", p.added)),
            LineKind::Removed => Some(("−", p.deleted)),
            LineKind::Context => None,
        };
        if let Some((sign, color)) = sign {
            ui.painter().text(
                pos2(rect.left() + 2.0 * gutter + 8.0, y),
                egui::Align2::CENTER_CENTER,
                sign,
                code::font(),
                color,
            );
        }
        let mut text = rect;
        text.min.x += 2.0 * gutter + 18.0;
        self.paint_code(ui, doc, cell, cell.kind == LineKind::Removed, text);
    }

    fn paint_side(
        &self,
        ui: &egui::Ui,
        doc: &Loaded,
        rect: Rect,
        cell: Option<Cell>,
        old_side: bool,
        gutter: f32,
    ) {
        let p = Palette::of(ui);
        let Some(cell) = cell else {
            ui.painter().rect_filled(rect, 0.0, p.sidebar_bg);
            return;
        };
        self.row_background(ui, rect, cell);
        let y = rect.center().y;
        if let Some(n) = if old_side { cell.old } else { cell.new } {
            code::number(ui, pos2(rect.left() + gutter - 4.0, y), n);
        }
        let mut text = rect;
        text.min.x += gutter + 8.0;
        self.paint_code(ui, doc, cell, old_side, text);
    }
}

impl Feature for DiffTool {
    fn show(&mut self, ui: &mut egui::Ui) -> FeatureEvent {
        let ctx = ui.ctx().clone();
        self.poll();
        if let Some((dark, ..)) = self.colors
            && dark != ui.visuals().dark_mode
            && !self.coloring.running()
        {
            self.colorize(ui.visuals().dark_mode);
        }
        self.keys(&ctx);
        let p = Palette::of(ui);
        ui.painter().rect_filled(ui.available_rect_before_wrap(), 0.0, p.bg);
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            self.header(ui);
            self.selection_bar(ui);
            self.body(ui);
        });
        if let Some(action) = common::confirm(&ctx, &mut self.confirm) {
            self.run(action);
        }
        self.events.next(&ctx)
    }

    fn refresh(&mut self) {
        // A running action reloads on its own when it is done.
        if self.load.running() {
            // Do not restart: constant changes would starve the view.
            self.again = true;
        } else if !self.action.running() {
            self.reload();
        }
    }
}

#[cfg(test)]
impl DiffTool {
    /// Headless tests: whether all background work has finished.
    pub(super) fn idle(&self) -> bool {
        !self.load.running() && !self.coloring.running() && !self.action.running()
    }

    pub(super) fn set_view(&mut self, split: bool, full: bool) {
        (self.split, self.full) = (split, full);
        self.rebuild();
    }

    pub(super) fn loaded(&self) -> Option<&Loaded> {
        self.doc.as_ref()?.as_ref().ok()
    }

    pub(super) fn is_colored(&self) -> bool {
        matches!(self.colors, Some((_, _, Some(_))))
    }
}
