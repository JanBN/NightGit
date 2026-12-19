//! The diff tool: unified or side by side, syntax and word highlighting,
//! staging / unstaging / discarding of hunks and lines.
use crate::ui::widgets::Pointer as _;
use crate::theme::{Radius, Space, TextSize};
use super::common::{self, Confirm, Events, Task};
use super::diffdoc::{self, Cell, LineId, Row};
use super::highlight::{self, Spans};
use super::{BlameView, ConflictEditor, Feature, FeatureEvent, HistoryView, code};
use crate::azure::{self, AzureRepo, FileVersion};
use crate::github::{FileVersion as GhFileVersion, GitHubRepo};
use crate::git::{self, DiffSource, FilePatch, HunkSelection, LineKind, PatchAction, RemoteRef, WebRemote};
use crate::model::{ChangeKind, FileChange};
use crate::theme::Palette;
use crate::ui::fonts::semibold;
use crate::ui::widgets;
use egui::{Color32, ColorImage, FontId, Key, Modifiers, Pos2, Rect, RichText, Sense, Stroke, TextureHandle, TextureOptions, UiBuilder, pos2, vec2};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::ops::Range;
use std::path::{Path, PathBuf};

/// Bigger files are only loaded on request.
const LARGE_FILE: u64 = 4_000_000;

#[derive(Clone)]
pub(super) enum Mode {
    Working { staged: bool, amend: bool },
    Readonly(DiffSource),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum ImageDiffMode {
    #[default]
    SideBySide,
    Swipe,
    OnionSkin,
    PixelDiff,
}

impl ImageDiffMode {
    const ALL: [Self; 4] = [Self::SideBySide, Self::Swipe, Self::OnionSkin, Self::PixelDiff];

    fn label(self) -> &'static str {
        match self {
            Self::SideBySide => "Side-by-side",
            Self::Swipe => "Swipe",
            Self::OnionSkin => "Onion skin",
            Self::PixelDiff => "Pixel diff",
        }
    }
}

pub(super) struct ImageSide {
    pub image: ColorImage,
    pub dims: [u32; 2],
    pub bytes: usize,
}

pub(super) struct ImageDiffData {
    pub old: Option<ImageSide>,
    pub new: Option<ImageSide>,
}

#[derive(Default)]
struct ImageTextures {
    old: Option<TextureHandle>,
    new: Option<TextureHandle>,
    diff: Option<TextureHandle>,
}

#[derive(Clone)]
enum RemoteKind {
    Azure(AzureRepo),
    GitHub(GitHubRepo),
    Web(WebRemote),
}

#[derive(Clone)]
enum RemoteVersion {
    Branch(String),
    Commit(String),
}

#[derive(Clone)]
struct RemoteTarget {
    label: &'static str,
    kind: RemoteKind,
    version: RemoteVersion,
}

impl RemoteTarget {
    fn file_url(&self, path: &str, line: Option<(usize, usize)>) -> String {
        match &self.kind {
            RemoteKind::Azure(az) => {
                let ver = match &self.version {
                    RemoteVersion::Branch(b) => FileVersion::Branch(b),
                    RemoteVersion::Commit(c) => FileVersion::Commit(c),
                };
                az.file_url(path, ver, line)
            }
            RemoteKind::GitHub(gh) => {
                let ver = match &self.version {
                    RemoteVersion::Branch(b) => GhFileVersion::Branch(b),
                    RemoteVersion::Commit(c) => GhFileVersion::Commit(c),
                };
                gh.file_url(path, ver, line)
            }
            RemoteKind::Web(web) => {
                let ver = match &self.version {
                    RemoteVersion::Branch(b) => RemoteRef::Branch(b),
                    RemoteVersion::Commit(c) => RemoteRef::Commit(c),
                };
                web.file_url(path, ver, line)
            }
        }
    }
}

pub(super) struct Loaded {
    pub patch: FilePatch,
    pub old_lines: Vec<String>,
    pub new_lines: Vec<String>,
    marks: HashMap<LineId, Vec<Range<usize>>>,
    /// Sizes of both sides of a binary file.
    pub binary: Option<(Option<usize>, Option<usize>)>,
    pub images: Option<ImageDiffData>,
    pub submodule: Option<git::SubmoduleDiff>,
    /// Why single lines cannot be staged although this is a working diff.
    pub note: Option<String>,
    pub conflicted: bool,
    pub too_large: Option<u64>,
    remote: Option<RemoteTarget>,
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
            images: None,
            submodule: None,
            note: None,
            conflicted: false,
            too_large: None,
            remote: None,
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
    ignore_ws: bool,
    custom_hosts: &[String],
    github_custom_hosts: &[String],
) -> git::GitResult<Loaded> {
    let mut doc = Loaded::empty();
    doc.remote = resolve_remote(repo, change, mode, custom_hosts, github_custom_hosts);
    let source = match mode {
        Mode::Working { staged: true, amend: true } => DiffSource::StagedAmend,
        Mode::Working { staged: true, amend: false } => DiffSource::Staged,
        Mode::Working { staged: false, .. } => DiffSource::WorkTree,
        Mode::Readonly(source) => source.clone(),
    };
    if matches!(mode, Mode::Working { .. }) && change.kind == ChangeKind::Conflicted {
        doc.conflicted = true;
        return Ok(doc);
    }
    let on_disk = repo.join(&change.path);
    let working = matches!(source, DiffSource::WorkTree | DiffSource::Staged | DiffSource::StagedAmend);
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
        doc.images = try_load_image_diff(contents.old.as_deref(), contents.new.as_deref());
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
        Mode::Working { staged, amend } => {
            if ignore_ws {
                let text = git::diff_file_amend_opts(repo, change, *staged, *amend, true)?;
                doc.note = Some("Whitespace changes hidden (disable Ignore ws to stage lines).".into());
                git::parse_diff(&text)
            } else {
                match git::file_patch_amend(repo, change, *staged, *amend) {
                    Ok(patch) => patch,
                    // Not UTF-8 and the like: still show it, only without line actions.
                    Err(reason) => {
                        let text = git::diff_file_amend_opts(repo, change, *staged, *amend, false)
                            .map_err(|_| reason.clone())?;
                        doc.note = Some(reason);
                        git::parse_diff(&text)
                    }
                }
            }
        }
        Mode::Readonly(source) => {
            let text = match source {
                DiffSource::WorkTree => git::diff_file_opts(repo, change, false, ignore_ws)?,
                DiffSource::Staged => git::diff_file_opts(repo, change, true, ignore_ws)?,
                DiffSource::StagedAmend => {
                    git::diff_file_amend_opts(repo, change, true, true, ignore_ws)?
                }
                DiffSource::Commit(hash) if change.kind == ChangeKind::Untracked => {
                    git::stash_diff(repo, hash, change)?
                }
                DiffSource::Commit(hash) => git::commit_diff_opts(repo, hash, &change.path, ignore_ws)?,
                DiffSource::Range(from, to) => {
                    git::diff_revs_opts(repo, from, to, change, ignore_ws)?
                }
            };
            git::parse_diff(&text)
        }
    };
    let is_subproject = doc
        .patch
        .hunks
        .iter()
        .any(|h| h.lines.iter().any(|l| l.text.starts_with("Subproject commit ")));
    if is_subproject {
        let mut raw = String::new();
        for h in &doc.patch.hunks {
            for l in &h.lines {
                let prefix = match l.kind {
                    LineKind::Removed => '-',
                    LineKind::Added => '+',
                    LineKind::Context => ' ',
                };
                raw.push(prefix);
                raw.push_str(&l.text);
                raw.push('\n');
            }
        }
        doc.submodule = git::submodule_diff_from_text(repo, &change.path, &raw);
    }
    Ok(doc.finish())
}

#[derive(Clone)]
enum Action {
    Lines(PatchAction, Vec<HunkSelection>),
    StageFile,
    UnstageFile,
    DiscardFile,
}

type Colors = ((bool, u64), Option<Vec<Spans>>, Option<Vec<Spans>>);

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
    ignore_ws: bool,
    /// Markdown shown formatted, and that rendering of the loaded diff.
    rendered: bool,
    md_diff: Option<Vec<crate::ui::markdown::DiffBlock>>,
    md_current: Option<usize>,
    md_scroll: bool,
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
    image_mode: ImageDiffMode,
    swipe_pos: f32,
    onion_alpha: f32,
    image_textures: Option<ImageTextures>,
    context_row: Option<usize>,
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
        Self::working_amend(repo, change, staged, false, ctx)
    }

    /// Working tree or index diff; when `staged && amend`, compares index against `HEAD`'s parent.
    pub fn working_amend(
        repo: PathBuf,
        change: FileChange,
        staged: bool,
        amend: bool,
        ctx: &egui::Context,
    ) -> Self {
        Self::create(repo, change, Mode::Working { staged, amend }, ctx)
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
            ignore_ws: pref(ctx, "diff-ignore-ws"),
            rendered: false,
            md_diff: None,
            md_current: None,
            md_scroll: false,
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
            image_mode: ImageDiffMode::SideBySide,
            swipe_pos: 0.5,
            onion_alpha: 0.5,
            image_textures: None,
            context_row: None,
        };
        tool.reload();
        tool
    }

    pub(crate) fn embedded(mut self) -> Self {
        self.embedded = true;
        self
    }

    fn reload(&mut self) {
        self.image_textures = None;
        let (repo, change, mode, force, ignore_ws) = (
            self.repo.clone(),
            self.change.clone(),
            self.mode.clone(),
            self.force_large,
            self.ignore_ws,
        );
        let custom_hosts: Vec<String> = self
            .ctx
            .data(|d| d.get_temp(egui::Id::unique("azure-custom-hosts")))
            .unwrap_or_default();
        let github_custom_hosts: Vec<String> = self
            .ctx
            .data(|d| d.get_temp(egui::Id::unique("github-custom-hosts")))
            .unwrap_or_default();
        self.load.start(&self.ctx, move || load(&repo, &change, &mode, force, ignore_ws, &custom_hosts, &github_custom_hosts));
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

    fn colorize(&mut self, key: (bool, u64)) {
        let Some(Ok(doc)) = &self.doc else { return };
        let path = self.change.path.clone();
        let old_path = self.change.old_path.clone().unwrap_or_else(|| path.clone());
        let (old, new) = (doc.old_lines.clone(), doc.new_lines.clone());
        let dark = key.0;
        self.coloring.start(&self.ctx, move || {
            Ok((
                key,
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
            self.md_diff = None;
            self.rebuild();
            // Keep the colors when only the repository state changed.
            if !same_text || self.colors.is_none() {
                self.colors = None;
                let key = (
                    self.ctx.global_style().visuals.dark_mode,
                    crate::theme::theme_revision(&self.ctx),
                );
                self.colorize(key);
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
        let amend = matches!(self.mode, Mode::Working { amend: true, .. });
        self.action.start(&self.ctx, move || {
            let paths: Vec<String> =
                change.old_path.iter().chain([&change.path]).cloned().collect();
            match action {
                Action::Lines(action, selection) => {
                    git::apply_selection(&repo, &patch, &selection, action)
                }
                Action::StageFile => git::stage(&repo, &paths),
                Action::UnstageFile => {
                    if amend {
                        git::unstage_amend(&repo, std::slice::from_ref(&change.path))
                    } else {
                        git::unstage(&repo, std::slice::from_ref(&change.path))
                    }
                }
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

    fn copy_selection(&self, ctx: &egui::Context) {
        if self.selection.is_empty() {
            return;
        }
        let Some(Ok(doc)) = &self.doc else { return };
        let text: Vec<&str> = self
            .selection
            .iter()
            .map(|&(h, l)| doc.patch.hunks[h].lines[l].text.trim_end_matches('\r'))
            .collect();
        ctx.copy_text(text.join("\n"));
    }

    /// 1-based line range for the current selection, or the right-clicked row if nothing is selected.
    fn selection_line_range(&self, doc: &Loaded, fallback_row: Option<usize>) -> Option<(usize, usize)> {
        if !self.selection.is_empty() {
            let new_bounds = self
                .selection
                .iter()
                .filter_map(|&(h, l)| doc.patch.hunks[h].lines[l].new_line)
                .fold(None::<(u32, u32)>, |acc, n| {
                    Some(match acc {
                        Some((lo, hi)) => (lo.min(n), hi.max(n)),
                        None => (n, n),
                    })
                });
            if let Some((lo, hi)) = new_bounds {
                return Some((lo as usize, hi as usize));
            }
            let old_bounds = self
                .selection
                .iter()
                .filter_map(|&(h, l)| doc.patch.hunks[h].lines[l].old_line)
                .fold(None::<(u32, u32)>, |acc, n| {
                    Some(match acc {
                        Some((lo, hi)) => (lo.min(n), hi.max(n)),
                        None => (n, n),
                    })
                });
            return old_bounds.map(|(lo, hi)| (lo as usize, hi as usize));
        }
        let row = self.rows.get(fallback_row?)?;
        let line = row.cells().find_map(|c| c.new.or(c.old))?;
        Some((line as usize, line as usize))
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
        if !ctx.text_edit_focused()
            && !ctx.any_popup_open()
            && ctx.memory(|m| m.top_modal_layer().is_none())
        {
            if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::J)) {
                self.jump(true);
            }
            if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::K)) {
                self.jump(false);
            }
        }
        let copy = ctx.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Copy)));
        if copy && !self.selection.is_empty() {
            self.copy_selection(ctx);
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
            Mode::Working { staged: true, amend: true } => "Staged changes (Amend)".to_string(),
            Mode::Working { staged: true, amend: false } => "Staged changes".to_string(),
            Mode::Working { staged: false, .. } => "Working tree".to_string(),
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
        let mut ws_changed = false;
        let (mut split, mut full, mut ignore_ws) = (self.split, self.full, self.ignore_ws);
        let mut rendered = self.rendered;
        let close = common::header(ui, name, &context, !self.embedded, |ui| {
            if !self.embedded {
                if ui.add(egui::Button::new("Blame").frame_when_inactive(false)).clicked() {
                    open = Some(false);
                }
                if ui.add(egui::Button::new("History").frame_when_inactive(false)).clicked() {
                    open = Some(true);
                }
            }
            if let Mode::Working { staged, .. } = self.mode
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
                    ws_changed |= ui
                        .toggle_value(&mut ignore_ws, "Ignore ws")
                        .on_hover_text("Ignore whitespace changes (-w)")
                        .changed();
                    if crate::ui::markdown::is_markdown(&self.change.path) {
                        ui.toggle_value(&mut rendered, "Rendered")
                            .on_hover_text("Show the Markdown formatted, with changed parts marked");
                    }
                    ui.separator();
                    let md_view = rendered && crate::ui::markdown::is_markdown(&self.change.path);
                    let md_groups = self.md_diff.as_deref().map_or(0, crate::ui::markdown::change_groups);
                    let some = if md_view { md_groups > 0 } else { !self.changes.is_empty() };
                    let prev = ui.add_enabled(some, egui::Button::new("Prev").frame_when_inactive(false));
                    if prev.on_hover_text("Previous change (Shift+F7)").clicked() {
                        jump = Some(false);
                    }
                    let next = ui.add_enabled(some, egui::Button::new("Next").frame_when_inactive(false));
                    if next.on_hover_text("Next change (F7)").clicked() {
                        jump = Some(true);
                    }
                    let (cur, total) = if md_view {
                        (self.md_current, md_groups)
                    } else {
                        (self.current, self.changes.len())
                    };
                    if let Some(c) = cur {
                        let position = format!("{}/{}", c + 1, total);
                        ui.label(RichText::new(position).color(p.text_dim));
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(RichText::new(format!("−{}", stats.1)).color(p.deleted));
                        ui.label(RichText::new(format!("+{}", stats.0)).color(p.added));
                    });
                });
            });
        common::separator(ui);
        if rendered != self.rendered {
            self.rendered = rendered;
            self.md_current = None;
        }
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
        if ws_changed {
            self.ignore_ws = ignore_ws;
            set_pref(ui.ctx(), "diff-ignore-ws", ignore_ws);
            self.current = None;
            self.reload();
        }
        if let Some(forward) = jump {
            if self.rendered && crate::ui::markdown::is_markdown(&self.change.path) {
                let groups = self.md_diff.as_deref().map_or(0, crate::ui::markdown::change_groups);
                self.md_current = diffdoc::step_change(groups, self.md_current, forward);
                self.md_scroll = true;
            } else {
                self.jump(forward);
            }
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
        let Mode::Working { staged, .. } = self.mode else { return };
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
            ui.label(RichText::new(text).font(semibold(TextSize::MD)));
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
                    ui.label(RichText::new("This file is in conflict").font(semibold(TextSize::LG)));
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
                    ui.label(RichText::new("Large file").font(semibold(TextSize::LG)));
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
            if doc.images.is_some() {
                self.render_image_diff(ui, &p);
                return;
            }
            let size = |s: Option<usize>| s.map_or("none".to_string(), |n| format!("{n} bytes"));
            let text = format!("Before: {}   After: {}", size(old), size(new));
            return widgets::empty_state(ui, "Binary file", &text);
        }
        if let Some(sub) = &doc.submodule {
            render_submodule_diff(ui, sub, &p);
            return;
        }
        if self.rendered && crate::ui::markdown::is_markdown(&self.change.path) {
            let diff = self.md_diff.get_or_insert_with(|| {
                let old = crate::ui::markdown::parse(&doc.old_lines.join("\n"));
                let new = crate::ui::markdown::parse(&doc.new_lines.join("\n"));
                crate::ui::markdown::diff(&old, &new)
            });
            let focus = if std::mem::take(&mut self.md_scroll) { self.md_current } else { None };
            crate::ui::markdown::show_diff(ui, diff, self.split, focus);
            return;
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

        let prev_scroll = ui.spacing().scroll;
        let prev_visuals = ui.visuals().clone();
        ui.spacing_mut().scroll = egui::style::ScrollStyle {
            floating: false,
            bar_width: 6.0,
            bar_inner_margin: 2.0,
            bar_outer_margin: 2.0,
            ..prev_scroll
        };
        {
            let w = &mut ui.visuals_mut().widgets;
            let pill = egui::CornerRadius::same(3);
            w.inactive.fg_stroke.color = p.text_dim.gamma_multiply(0.40);
            w.hovered.fg_stroke.color = p.text_dim.gamma_multiply(0.70);
            w.active.fg_stroke.color = p.text_dim.gamma_multiply(0.90);
            w.inactive.corner_radius = pill;
            w.hovered.corner_radius = pill;
            w.active.corner_radius = pill;
        }

        const MARKER_GUTTER: f32 = 6.0;
        let cw = code::char_width(ui);
        let gutter = cw * 6.0 + 8.0;
        let bar = ui.spacing().scroll.allocated_width();
        let width = (ui.available_width() - bar - MARKER_GUTTER).max(1.0);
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
            Mode::Working { staged, .. } if doc.note.is_none() => Some(staged),
            _ => None,
        };
        let busy = self.action.running() || self.load.running();
        let mut clicked_action: Option<(PatchAction, usize)> = None;
        let mut expand = None;
        let mut pointer = None;
        let rows = &self.rows;
        let current = self.current.map(|c| self.changes[c]);
        let mut right_click_row = None;
        let area_out = area.show_viewport(ui, |ui, viewport| {
            *ui.visuals_mut() = prev_visuals.clone();
            let total = rows.len() as f32 * code::ROW;
            ui.set_height(total);
            ui.set_width(width);
            let origin = ui.max_rect().min;
            let content = Rect::from_min_size(origin, vec2(width, total));
            let response = ui.interact(content, ui.scope_id().with("lines"), Sense::click_and_drag());
            if response.secondary_clicked()
                && let Some(pos) = response.interact_pointer_pos()
            {
                let row = ((pos.y - origin.y) / code::ROW).max(0.0) as usize;
                if row < rows.len() {
                    right_click_row = Some(row);
                }
            }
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
                            FontId::monospace(TextSize::SM),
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
                        let small = |t: &str| egui::Button::new(RichText::new(t).size(TextSize::SM));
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
                        let fill = if hovered { p.hover } else { p.panel_bg };
                        ui.painter().rect_filled(rect, 0.0, fill);
                        ui.painter().text(
                            rect.center(),
                            egui::Align2::CENTER_CENTER,
                            format!("···  {count} unchanged lines  ···"),
                            FontId::proportional(TextSize::SM),
                            p.text_dim,
                        );
                        if hovered && response.hovered() {
                            ui.set_cursor_icon(egui::CursorIcon::PointingHand);
                        }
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
            response
        });
        *ui.visuals_mut() = prev_visuals;
        ui.spacing_mut().scroll = prev_scroll;
        if let Some(row) = right_click_row {
            self.context_row = Some(row);
        }
        let mut copy_clicked = false;
        let mut open_url: Option<String> = None;
        let has_selection = !self.selection.is_empty();
        let line_range = self.selection_line_range(doc, self.context_row);
        let remote_info = doc
            .remote
            .as_ref()
            .map(|r| (r.label, r.file_url(&self.change.path, line_range)));
        let disabled_reason = if matches!(self.mode, Mode::Working { .. })
            && self.change.kind == ChangeKind::Untracked
        {
            "Untracked file is not on remote"
        } else {
            "No supported remote configured for this repository"
        };
        area_out.inner.context_menu(|ui| {
            ui.set_min_width(200.0);
            if ui
                .add_enabled(has_selection, egui::Button::new("Copy"))
                .on_disabled_hover_text("Select lines first")
                .clicked()
            {
                copy_clicked = true;
                ui.close();
            }
            ui.separator();
            let remote_label = match &remote_info {
                Some((label, _)) => format!("Open in Remote ({label})"),
                None => "Open in Remote".to_string(),
            };
            let btn = ui
                .add_enabled(remote_info.is_some(), egui::Button::new(remote_label))
                .on_disabled_hover_text(disabled_reason);
            let btn = if let Some((_, url)) = &remote_info {
                btn.on_hover_text(url)
            } else {
                btn
            };
            if btn.clicked() {
                open_url = remote_info.as_ref().map(|(_, u)| u.clone());
                ui.close();
            }
        });
        if copy_clicked {
            self.copy_selection(ui.ctx());
        }
        if let Some(url) = open_url
            && let Err(e) = azure::open_in_browser(&url)
        {
            self.events.error(e);
        }
        // Paint change markers in the gutter just to the left of the vertical scrollbar.
        if !self.rows.is_empty() {
            let track = area_out.inner_rect;
            let bar_x0 = (track.right() - 5.0).max(track.left());
            let bar_x1 = (track.right() - 2.0).max(bar_x0);
            let total = self.rows.len() as f32;
            let h = track.height();
            if h > 16.0 && bar_x1 > bar_x0 {
                let mut i = 0;
                while i < self.rows.len() {
                    if let Some(col_kind) = row_marker_kind(&self.rows[i]) {
                        let start = i;
                        while i + 1 < self.rows.len()
                            && row_marker_kind(&self.rows[i + 1]) == Some(col_kind)
                        {
                            i += 1;
                        }
                        let y0 = track.top() + (start as f32 / total) * h;
                        let y1 = (track.top() + ((i + 1) as f32 / total) * h).max(y0 + 2.5);
                        let color = match col_kind {
                            LineKind::Added => p.added,
                            LineKind::Removed => p.deleted,
                            LineKind::Context => p.modified,
                        };
                        ui.painter().rect_filled(
                            Rect::from_min_max(pos2(bar_x0, y0), pos2(bar_x1, y1.min(track.bottom()))),
                            1.0,
                            color.gamma_multiply(0.85),
                        );
                    }
                    i += 1;
                }
                // Click or drag on the marker strip to jump directly to that part of the diff.
                let strip = Rect::from_min_max(pos2(bar_x0 - 1.0, track.top()), pos2(track.right(), track.bottom()));
                let strip_resp = ui
                    .interact(strip, ui.scope_id().with("diff-minimap"), Sense::click_and_drag())
                    .on_hover_cursor(egui::CursorIcon::PointingHand);
                if (strip_resp.clicked() || strip_resp.dragged())
                    && let Some(pos) = strip_resp.interact_pointer_pos()
                {
                    let frac = ((pos.y - track.top()) / h).clamp(0.0, 1.0);
                    self.scroll_to = Some(((frac * total) as usize).min(self.rows.len().saturating_sub(1)));
                }
            }
        }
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
                FontId::proportional(TextSize::XS),
                p.text_dim,
            );
        }
    }

    fn row_background(&self, ui: &egui::Ui, rect: Rect, cell: Cell) {
        let p = Palette::of(ui);
        let fill = match cell.kind {
            LineKind::Added => p.diff_added_bg,
            LineKind::Removed => p.diff_removed_bg,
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
            ui.painter().rect_filled(rect, 0.0, p.panel_bg);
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
        let key = (ui.visuals().dark_mode, crate::theme::theme_revision(&ctx));
        if let Some((cached, ..)) = self.colors
            && cached != key
            && !self.coloring.running()
        {
            self.colorize(key);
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

impl DiffTool {
    fn render_image_diff(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let Some(Ok(doc)) = &self.doc else { return };
        let Some(images) = &doc.images else { return };

        if self.image_textures.is_none() {
            let ctx = ui.ctx();
            let tex = ImageTextures {
                old: images.old.as_ref().map(|s| {
                    ctx.load_texture(
                        format!("imgdiff-old-{}", self.change.path),
                        s.image.clone(),
                        TextureOptions::LINEAR,
                    )
                }),
                new: images.new.as_ref().map(|s| {
                    ctx.load_texture(
                        format!("imgdiff-new-{}", self.change.path),
                        s.image.clone(),
                        TextureOptions::LINEAR,
                    )
                }),
                diff: match (&images.old, &images.new) {
                    (Some(a), Some(b)) => {
                        let px = compute_pixel_diff(a, b, Palette::of(ui).deleted);
                        Some(ctx.load_texture(
                            format!("imgdiff-px-{}", self.change.path),
                            px,
                            TextureOptions::LINEAR,
                        ))
                    }
                    _ => None,
                },
            };
            self.image_textures = Some(tex);
        }

        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            for mode in ImageDiffMode::ALL {
                let enabled = match mode {
                    ImageDiffMode::SideBySide => true,
                    ImageDiffMode::Swipe | ImageDiffMode::OnionSkin | ImageDiffMode::PixelDiff => {
                        images.old.is_some() && images.new.is_some()
                    }
                };
                if ui
                    .add_enabled(
                        enabled,
                        egui::Button::selectable(self.image_mode == mode, mode.label()),
                    )
                    .clicked()
                {
                    self.image_mode = mode;
                }
            }
            ui.separator();
            match self.image_mode {
                ImageDiffMode::Swipe => {
                    ui.label(RichText::new("Split:").color(p.text_dim));
                    ui.add(egui::Slider::new(&mut self.swipe_pos, 0.0..=1.0).show_value(false)).pointer();
                }
                ImageDiffMode::OnionSkin => {
                    ui.label(RichText::new("Blend:").color(p.text_dim));
                    ui.add(egui::Slider::new(&mut self.onion_alpha, 0.0..=1.0).show_value(false)).pointer();
                }
                _ => {}
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let fmt = |side: Option<&ImageSide>| match side {
                    Some(s) => format!("{}×{} ({:.1} KB)", s.dims[0], s.dims[1], s.bytes as f32 / 1024.0),
                    None => "none".to_string(),
                };
                ui.label(
                    RichText::new(format!("{}  →  {}", fmt(images.old.as_ref()), fmt(images.new.as_ref())))
                        .font(FontId::monospace(TextSize::XS))
                        .color(p.text_dim),
                );
            });
        });
        ui.separator();

        let Some(tex) = &self.image_textures else { return };
        let avail = ui.available_size();
        let draw_fit = |ui: &mut egui::Ui, rect: Rect, handle: &TextureHandle, tint: Color32| {
            let sz = handle.resolution_vec2();
            if sz.x <= 0.0 || sz.y <= 0.0 || rect.width() <= 0.0 || rect.height() <= 0.0 {
                return rect;
            }
            let scale = (rect.width() / sz.x).min(rect.height() / sz.y).min(1.0);
            let draw_sz = sz * scale;
            let dst = Rect::from_center_size(rect.center(), draw_sz);
            ui.painter().rect_stroke(dst, 2.0, Stroke::new(1.0, p.border), egui::StrokeKind::Outside);
            ui.painter().image(
                handle.id(),
                dst,
                Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)),
                tint,
            );
            dst
        };

        match self.image_mode {
            ImageDiffMode::SideBySide => {
                let half_w = ((avail.x - 16.0) * 0.5).max(80.0);
                let h = (avail.y - 28.0).max(80.0);
                ui.horizontal_top(|ui| {
                    ui.vertical(|ui| {
                        ui.set_width(half_w);
                        ui.label(RichText::new("Before").font(semibold(TextSize::SM)).color(p.deleted));
                        let (rect, _) = ui.allocate_exact_size(vec2(half_w, h), Sense::hover());
                        if let Some(old) = &tex.old {
                            draw_fit(ui, rect.shrink(6.0), old, Color32::WHITE);
                        } else {
                            ui.painter().text(
                                rect.center(),
                                egui::Align2::CENTER_CENTER,
                                "No previous image",
                                FontId::proportional(TextSize::MD),
                                p.text_dim,
                            );
                        }
                    });
                    ui.separator();
                    ui.vertical(|ui| {
                        ui.set_width(half_w);
                        ui.label(RichText::new("After").font(semibold(TextSize::SM)).color(p.added));
                        let (rect, _) = ui.allocate_exact_size(vec2(half_w, h), Sense::hover());
                        if let Some(new) = &tex.new {
                            draw_fit(ui, rect.shrink(6.0), new, Color32::WHITE);
                        } else {
                            ui.painter().text(
                                rect.center(),
                                egui::Align2::CENTER_CENTER,
                                "Deleted image",
                                FontId::proportional(TextSize::MD),
                                p.text_dim,
                            );
                        }
                    });
                });
            }
            ImageDiffMode::Swipe => {
                let (rect, resp) = ui.allocate_exact_size(avail, Sense::click_and_drag());
                let resp = resp.on_hover_and_drag_cursor(egui::CursorIcon::ResizeHorizontal);
                let (Some(old), Some(new)) = (&tex.old, &tex.new) else { return };
                let sz = new.resolution_vec2().max(old.resolution_vec2());
                let scale = ((rect.width() - 16.0) / sz.x).min((rect.height() - 16.0) / sz.y).min(1.0);
                let dst = Rect::from_center_size(rect.center(), sz * scale);
                if (resp.dragged() || resp.clicked())
                    && let Some(pos) = resp.interact_pointer_pos()
                {
                    self.swipe_pos = ((pos.x - dst.left()) / dst.width().max(1.0)).clamp(0.0, 1.0);
                }
                let split_x = dst.left() + dst.width() * self.swipe_pos;
                let left_rect = Rect::from_min_max(dst.min, pos2(split_x, dst.max.y));
                let right_rect = Rect::from_min_max(pos2(split_x, dst.min.y), dst.max);
                ui.painter().image(
                    old.id(),
                    left_rect,
                    Rect::from_min_max(Pos2::ZERO, pos2(self.swipe_pos, 1.0)),
                    Color32::WHITE,
                );
                ui.painter().image(
                    new.id(),
                    right_rect,
                    Rect::from_min_max(pos2(self.swipe_pos, 0.0), pos2(1.0, 1.0)),
                    Color32::WHITE,
                );
                ui.painter().rect_stroke(dst, 2.0, Stroke::new(1.0, p.border), egui::StrokeKind::Outside);
                ui.painter().vline(split_x, dst.y_range(), Stroke::new(2.0, p.accent));
            }
            ImageDiffMode::OnionSkin => {
                let (rect, _) = ui.allocate_exact_size(avail, Sense::hover());
                if let Some(old) = &tex.old {
                    draw_fit(ui, rect.shrink(8.0), old, Color32::WHITE);
                }
                if let Some(new) = &tex.new {
                    let alpha = (self.onion_alpha * 255.0).round() as u8;
                    draw_fit(ui, rect.shrink(8.0), new, Color32::from_white_alpha(alpha));
                }
            }
            ImageDiffMode::PixelDiff => {
                let (rect, _) = ui.allocate_exact_size(avail, Sense::hover());
                if let Some(diff) = &tex.diff {
                    draw_fit(ui, rect.shrink(8.0), diff, Color32::WHITE);
                }
            }
        }
    }
}

fn row_marker_kind(row: &Row) -> Option<LineKind> {
    let mut has_add = false;
    let mut has_del = false;
    for cell in row.cells() {
        match cell.kind {
            LineKind::Added => has_add = true,
            LineKind::Removed => has_del = true,
            LineKind::Context => {}
        }
    }
    match (has_add, has_del) {
        (true, true) => Some(LineKind::Context), // modified (both sides)
        (true, false) => Some(LineKind::Added),
        (false, true) => Some(LineKind::Removed),
        (false, false) => None,
    }
}

fn try_load_image_diff(old: Option<&[u8]>, new: Option<&[u8]>) -> Option<ImageDiffData> {
    let decode = |bytes: &[u8]| -> Option<ImageSide> {
        let img = image::load_from_memory(bytes).ok()?;
        let rgba = img.to_rgba8();
        let (w, h) = rgba.dimensions();
        Some(ImageSide {
            image: ColorImage::from_rgba_unmultiplied([w as usize, h as usize], rgba.as_raw()),
            dims: [w, h],
            bytes: bytes.len(),
        })
    };
    let old_side = old.and_then(decode);
    let new_side = new.and_then(decode);
    if old_side.is_none() && new_side.is_none() {
        return None;
    }
    Some(ImageDiffData { old: old_side, new: new_side })
}

fn compute_pixel_diff(a: &ImageSide, b: &ImageSide, diff_color: Color32) -> ColorImage {
    let w = a.dims[0].max(b.dims[0]) as usize;
    let h = a.dims[1].max(b.dims[1]) as usize;
    let mut pixels = Vec::with_capacity(w * h);
    for y in 0..h {
        for x in 0..w {
            let pa = (x < a.dims[0] as usize && y < a.dims[1] as usize)
                .then(|| a.image.pixels()[y * a.dims[0] as usize + x]);
            let pb = (x < b.dims[0] as usize && y < b.dims[1] as usize)
                .then(|| b.image.pixels()[y * b.dims[0] as usize + x]);
            let col = match (pa, pb) {
                (Some(ca), Some(cb)) if ca == cb => {
                    let luma = ((ca.r() as u16 + ca.g() as u16 + ca.b() as u16) / 6) as u8;
                    Color32::from_rgba_unmultiplied(luma, luma, luma, ca.a() / 2)
                }
                _ => diff_color,
            };
            pixels.push(col);
        }
    }
    ColorImage::new([w, h], pixels)
}

fn render_submodule_diff(ui: &mut egui::Ui, sub: &git::SubmoduleDiff, p: &Palette) {
    fn short(s: &str) -> &str {
        if s.len() > 8 { &s[..8] } else { s }
    }
    egui::Frame::new()
        .inner_margin(egui::Margin::same(16))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Submodule pointer").font(semibold(TextSize::LG)).color(p.text));
                if sub.dirty {
                    ui.label(
                        RichText::new("dirty working tree")
                            .small()
                            .color(p.modified),
                    );
                }
                if sub.reversed {
                    ui.label(
                        RichText::new("moved backward")
                            .small()
                            .color(p.deleted),
                    );
                }
                if !sub.initialized {
                    ui.label(
                        RichText::new("not initialized locally")
                            .small()
                            .color(p.text_dim),
                    );
                }
            });
            ui.add_space(Space::SM);

            egui::Frame::new()
                .fill(p.panel_bg)
                .stroke(Stroke::new(1.0, p.border))
                .corner_radius(Radius::MD)
                .inner_margin(egui::Margin::same(10))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        let old_txt = sub.old_sha.as_deref().map(short).unwrap_or("none");
                        let new_txt = sub.new_sha.as_deref().map(short).unwrap_or("none");
                        ui.label(
                            RichText::new(format!("- {old_txt}"))
                                .monospace()
                                .color(p.deleted),
                        );
                        ui.label(RichText::new("→").color(p.text_dim));
                        ui.label(
                            RichText::new(format!("+ {new_txt}"))
                                .monospace()
                                .color(p.added),
                        );
                        if sub.dirty {
                            ui.label(RichText::new("(with uncommitted changes)").small().color(p.modified));
                        }
                    });
                });

            ui.add_space(Space::MD);
            if !sub.commits.is_empty() {
                let heading = if sub.reversed {
                    format!("Commits removed ({}):", sub.commits.len())
                } else {
                    format!("Commits included ({}):", sub.commits.len())
                };
                ui.label(RichText::new(heading).font(semibold(TextSize::MD)).color(p.text));
                ui.add_space(Space::SM);
                egui::ScrollArea::vertical()
                    .id_salt("submodule_diff_commits")
                    .auto_shrink(false)
                    .show(ui, |ui| {
                        for c in &sub.commits {
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new(short(&c.hash))
                                        .monospace()
                                        .color(p.accent),
                                );
                                ui.label(RichText::new(&c.summary).color(p.text));
                            });
                        }
                    });
            } else if sub.old_sha == sub.new_sha && sub.dirty {
                ui.label(
                    RichText::new("Submodule HEAD is unchanged, but its working tree has uncommitted changes.")
                        .color(p.text_dim),
                );
            } else if !sub.initialized {
                ui.label(
                    RichText::new("Initialize the submodule to inspect the commits between these revisions.")
                        .color(p.text_dim),
                );
            }
        });
}

/// URL of a file on the hosted remote; `rev` is a commit (`None` = the checked-out branch),
/// `line` an optional 1-based line range.
pub fn remote_file_url(
    repo: &Path,
    path: &str,
    rev: Option<&str>,
    line: Option<(usize, usize)>,
    ctx: &egui::Context,
) -> Option<String> {
    let hosts = |key: &str| -> Vec<String> {
        ctx.data(|d| d.get_temp(egui::Id::unique(key))).unwrap_or_default()
    };
    let source = match rev {
        None => DiffSource::WorkTree,
        Some(r) => DiffSource::Commit(r.strip_suffix('^').unwrap_or(r).to_string()),
    };
    let change = FileChange { path: path.to_string(), old_path: None, kind: ChangeKind::Modified };
    let target = resolve_remote(
        repo,
        &change,
        &Mode::Readonly(source),
        &hosts("azure-custom-hosts"),
        &hosts("github-custom-hosts"),
    )?;
    Some(target.file_url(path, line))
}

fn resolve_remote(
    repo: &Path,
    change: &FileChange,
    mode: &Mode,
    custom_hosts: &[String],
    github_custom_hosts: &[String],
) -> Option<RemoteTarget> {
    if matches!(mode, Mode::Working { .. }) && change.kind == ChangeKind::Untracked {
        return None;
    }
    let remotes = git::remote_list(repo).ok()?;
    if remotes.is_empty() {
        return None;
    }
    let status = git::status(repo).ok();
    let upstream_parts = status
        .as_ref()
        .and_then(|s| s.upstream.as_deref())
        .and_then(|u| u.split_once('/'));

    let (preferred_remote, version) = match mode {
        Mode::Readonly(DiffSource::Commit(hash)) => {
            let pref = upstream_parts.map_or("origin", |(r, _)| r).to_string();
            (pref, RemoteVersion::Commit(hash.clone()))
        }
        Mode::Readonly(DiffSource::Range(_, to)) => {
            let pref = upstream_parts.map_or("origin", |(r, _)| r).to_string();
            let is_sha = (7..=40).contains(&to.len()) && to.bytes().all(|b| b.is_ascii_hexdigit());
            let ver = if is_sha {
                RemoteVersion::Commit(to.clone())
            } else {
                let branch = remotes
                    .iter()
                    .find_map(|r| to.strip_prefix(&format!("{}/", r.name)))
                    .unwrap_or(to);
                RemoteVersion::Branch(branch.to_string())
            };
            (pref, ver)
        }
        Mode::Working { .. }
        | Mode::Readonly(DiffSource::WorkTree | DiffSource::Staged | DiffSource::StagedAmend) => {
            if let Some((r_name, b_name)) = upstream_parts {
                (r_name.to_string(), RemoteVersion::Branch(b_name.to_string()))
            } else if let Some(s) = status.as_ref().filter(|s| !s.detached && !s.branch.is_empty()) {
                ("origin".to_string(), RemoteVersion::Branch(s.branch.clone()))
            } else if let Some(head) = status.as_ref().map(|s| &s.head).filter(|h| !h.is_empty()) {
                ("origin".to_string(), RemoteVersion::Commit(head.clone()))
            } else {
                let head = git::head_commit(repo).ok()?;
                ("origin".to_string(), RemoteVersion::Commit(head))
            }
        }
    };

    let parse_remote = |url: &str| -> Option<(&'static str, RemoteKind)> {
        if let Some(az) = AzureRepo::parse_with_custom_hosts(url, custom_hosts) {
            return Some(("Azure DevOps", RemoteKind::Azure(az)));
        }
        if let Some(gh) = GitHubRepo::parse_with_custom_hosts(url, github_custom_hosts) {
            return Some(("GitHub", RemoteKind::GitHub(gh)));
        }
        if let Some(web) = WebRemote::parse(url) {
            return Some((web.label(), RemoteKind::Web(web)));
        }
        None
    };

    // Try preferred remote first, then "origin", then any remaining remote.
    let mut ordered: Vec<&git::Remote> = Vec::with_capacity(remotes.len());
    if let Some(r) = remotes.iter().find(|r| r.name == preferred_remote) {
        ordered.push(r);
    }
    if preferred_remote != "origin"
        && let Some(r) = remotes.iter().find(|r| r.name == "origin")
    {
        ordered.push(r);
    }
    for r in &remotes {
        if !ordered.iter().any(|o| o.name == r.name) {
            ordered.push(r);
        }
    }

    for r in ordered {
        if let Some((label, kind)) = parse_remote(&r.fetch_url) {
            return Some(RemoteTarget { label, kind, version });
        }
    }
    None
}

#[cfg(test)]
impl Loaded {
    pub(super) fn remote_url(
        &self,
        path: &str,
        line: Option<(usize, usize)>,
    ) -> Option<(&'static str, String)> {
        self.remote.as_ref().map(|r| (r.label, r.file_url(path, line)))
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
