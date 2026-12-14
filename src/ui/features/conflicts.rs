//! Three way merge editor: ours and theirs side by side, the editable result
//! below, whole file choices for everything that cannot be merged by line.
use crate::ui::widgets::Pointer as _;
use crate::theme::{Radius, Space, TextSize};
use super::common::{self, Confirm, Events, Task};
use super::highlight::{self, Spans};
use super::{Feature, FeatureEvent, code};
use crate::git::{
    self, ConflictDocument, ConflictFile, ConflictKind, GitResult, OperationState, Resolution,
    Segment, Side, SideLabels,
};
use crate::theme::Palette;
use crate::ui::fonts::semibold;
use crate::ui::widgets;
use egui::text::{LayoutJob, TextFormat};
use egui::{FontId, Key, Modifiers, Rect, RichText, Sense, UiBuilder, pos2, vec2};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// Bigger results are shown read only (the choices still work).
const MAX_EDITABLE: usize = 400_000;
const BOM: char = '\u{feff}';

// ---------------------------------------------------------------- pure logic

fn lf(text: &str) -> String {
    text.replace("\r\n", "\n")
}

/// The result as shown in the editor: no byte order mark, '\n' line ends.
pub(super) fn editor_text(doc: &ConflictDocument, choices: &[Resolution]) -> String {
    let text = doc.resolve(choices);
    lf(text.strip_prefix(BOM).unwrap_or(&text))
}

/// What gets written to disk. Without manual edits this is exactly git's bytes;
/// edited text gets the file's line ending and byte order mark back.
pub(super) fn file_text(
    doc: &ConflictDocument,
    choices: &[Resolution],
    edited: Option<&str>,
) -> String {
    let Some(edited) = edited else { return doc.resolve(choices) };
    let mut text = lf(edited);
    if doc.crlf {
        text = text.replace('\n', "\r\n");
    }
    if doc.bom && !text.is_empty() && !text.starts_with(BOM) {
        text.insert(0, BOM);
    }
    text
}

/// The segments before the `index`-th conflict.
fn before(doc: &ConflictDocument, index: usize) -> ConflictDocument {
    let mut conflicts = 0;
    let end = doc
        .segments
        .iter()
        .position(|s| {
            let found = matches!(s, Segment::Conflict(_)) && conflicts == index;
            conflicts += matches!(s, Segment::Conflict(_)) as usize;
            found
        })
        .unwrap_or(doc.segments.len());
    ConflictDocument { segments: doc.segments[..end].to_vec(), ..doc.clone() }
}

/// Where in the manually edited text the untouched `index`-th conflict still is.
fn find_in_text(text: &str, doc: &ConflictDocument, index: usize) -> Option<(usize, usize)> {
    let raw = lf(&doc.hunks().nth(index)?.raw);
    // Several conflicts may be identical: keep their order.
    let rank = doc.hunks().take(index).filter(|h| lf(&h.raw) == raw).count();
    let found: Vec<usize> = text.match_indices(&raw).map(|(i, _)| i).collect();
    let start = *found.get(rank.min(found.len().checked_sub(1)?))?;
    Some((start, raw.len()))
}

/// Resolve one conflict inside manually edited text. None if that region was
/// already changed.
pub(super) fn apply_in_text(
    text: &str,
    doc: &ConflictDocument,
    index: usize,
    choice: &Resolution,
) -> Option<String> {
    let (start, len) = find_in_text(text, doc, index)?;
    let position = before(doc, index).segments.len();
    let hunk = Segment::Conflict(doc.hunks().nth(index)?.clone());
    let is_last = position + 1 == doc.segments.len();
    let single = ConflictDocument {
        segments: vec![hunk],
        bom: false,
        ours_no_eol: doc.ours_no_eol && is_last,
        theirs_no_eol: doc.theirs_no_eol && is_last,
        ..doc.clone()
    };
    let replacement = lf(&single.resolve(std::slice::from_ref(choice)));
    let mut out = text.to_string();
    out.replace_range(start..start + len, &replacement);
    Some(out)
}

/// Line of the result at which the `index`-th conflict (or its resolution) starts.
pub(super) fn result_line(
    doc: &ConflictDocument,
    choices: &[Resolution],
    text: &str,
    edited: bool,
    index: usize,
) -> usize {
    if edited && let Some((start, _)) = find_in_text(text, doc, index) {
        return text[..start].matches('\n').count();
    }
    before(doc, index).resolve(choices).matches('\n').count()
}

/// One row of the "ours | theirs" view.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum MergeRow {
    /// Buttons of a conflict.
    Header(usize),
    /// Indices into the two line lists; `conflict` marks differing regions.
    Lines { ours: Option<usize>, theirs: Option<usize>, conflict: Option<usize> },
}

#[derive(Default)]
pub(super) struct Sides {
    pub ours: Vec<String>,
    pub theirs: Vec<String>,
    pub rows: Vec<MergeRow>,
    /// Row of every conflict header.
    pub headers: Vec<usize>,
}

/// Both versions of the file, aligned so that they scroll together.
pub(super) fn sides(doc: &ConflictDocument) -> Sides {
    let mut out = Sides::default();
    let split = |text: &str| text.split_terminator('\n').map(str::to_string).collect::<Vec<_>>();
    let mut index = 0;
    for segment in &doc.segments {
        match segment {
            Segment::Text(text) => {
                for line in split(text) {
                    out.rows.push(MergeRow::Lines {
                        ours: Some(out.ours.len()),
                        theirs: Some(out.theirs.len()),
                        conflict: None,
                    });
                    out.ours.push(line.clone());
                    out.theirs.push(line);
                }
            }
            Segment::Conflict(hunk) => {
                out.headers.push(out.rows.len());
                out.rows.push(MergeRow::Header(index));
                let (a, b) = (split(&hunk.ours), split(&hunk.theirs));
                for i in 0..a.len().max(b.len()) {
                    out.rows.push(MergeRow::Lines {
                        ours: (i < a.len()).then(|| out.ours.len() + i),
                        theirs: (i < b.len()).then(|| out.theirs.len() + i),
                        conflict: Some(index),
                    });
                }
                out.ours.extend(a);
                out.theirs.extend(b);
                index += 1;
            }
        }
    }
    out
}

// ---------------------------------------------------------------- loading

struct Listing {
    files: Vec<ConflictFile>,
    labels: SideLabels,
    operation: Option<OperationState>,
    /// Staged files that still contain conflict markers.
    leftovers: Vec<String>,
}

fn listing(repo: &Path) -> GitResult<Listing> {
    let files = git::conflicts(repo)?;
    let operation = git::operation_state(repo);
    let staged: Vec<String> = if operation.is_some() {
        git::status(repo)?.staged.into_iter().map(|c| c.path).take(200).collect()
    } else {
        Vec::new()
    };
    Ok(Listing {
        files,
        labels: git::conflict_labels(repo),
        leftovers: git::files_with_markers(repo, &staged),
        operation,
    })
}

enum Content {
    Merge(ConflictDocument),
    /// Only whole file choices.
    Whole { reason: String, preview: Vec<String>, preview_title: &'static str },
}

struct LoadedFile {
    file: ConflictFile,
    /// The work tree file when it was read.
    working: Option<Vec<u8>>,
    content: Content,
}

fn load_file(repo: &Path, path: &str) -> GitResult<LoadedFile> {
    let file = git::conflicts(repo)?
        .into_iter()
        .find(|f| f.path == path)
        .ok_or_else(|| format!("{path} is no longer in conflict."))?;
    let working = std::fs::read(repo.join(path)).ok();
    let mergeable = file.has_ours && file.has_theirs && !file.binary;
    let failure = if mergeable {
        match git::load_conflict(repo, path) {
            Ok(doc) => return Ok(LoadedFile { file, working, content: Content::Merge(doc) }),
            Err(e) => Some(e),
        }
    } else {
        None
    };
    let reason = failure.unwrap_or_else(|| {
        if file.submodule {
            "A submodule: choose which commit to keep.".into()
        } else if file.binary {
            "A binary file: choose one side.".into()
        } else {
            match file.kind {
                ConflictKind::DeletedByUs => "Deleted on our side, modified on theirs.".into(),
                ConflictKind::DeletedByThem => "Modified on our side, deleted on theirs.".into(),
                ConflictKind::BothDeleted => "Deleted on both sides.".into(),
                ConflictKind::AddedByUs => "Added only on our side (rename conflict).".into(),
                _ => "Added only on their side (rename conflict).".into(),
            }
        }
    });
    let mut preview = Vec::new();
    let mut preview_title = "";
    // Show the surviving version when only one side has the file.
    if !file.binary && file.has_ours != file.has_theirs {
        let versions = git::conflict_versions(repo, path)?;
        let (title, data) = if file.has_ours {
            ("Our version", versions.ours)
        } else {
            ("Their version", versions.theirs)
        };
        preview_title = title;
        preview = data.as_deref().map(code::lines).unwrap_or_default();
    }
    Ok(LoadedFile { file, working, content: Content::Whole { reason, preview, preview_title } })
}

struct Editor {
    loaded: LoadedFile,
    sides: Sides,
    choices: Vec<Resolution>,
    text: String,
    edited: bool,
    current: usize,
    /// The file changed on disk while there were unsaved choices.
    stale: bool,
    colors: Option<((bool, u64), Option<Vec<Spans>>, Option<Vec<Spans>>)>,
}

impl Editor {
    fn new(loaded: LoadedFile) -> Self {
        let (sides, choices, text) = match &loaded.content {
            Content::Merge(doc) => {
                let choices = vec![Resolution::Unresolved; doc.hunk_count()];
                let text = editor_text(doc, &choices);
                (sides(doc), choices, text)
            }
            Content::Whole { .. } => (Sides::default(), Vec::new(), String::new()),
        };
        Editor {
            loaded,
            sides,
            choices,
            text,
            edited: false,
            current: 0,
            stale: false,
            colors: None,
        }
    }

    fn dirty(&self) -> bool {
        self.edited || self.choices.iter().any(|c| *c != Resolution::Unresolved)
    }

    fn doc(&self) -> Option<&ConflictDocument> {
        match &self.loaded.content {
            Content::Merge(doc) => Some(doc),
            Content::Whole { .. } => None,
        }
    }

    fn is_resolved(&self, index: usize) -> bool {
        match self.doc() {
            Some(doc) if self.edited => find_in_text(&self.text, doc, index).is_none(),
            _ => self.choices.get(index).is_some_and(|c| *c != Resolution::Unresolved),
        }
    }

    /// Returns false when manual edits are in the way.
    fn choose(&mut self, index: usize, choice: Resolution) -> bool {
        let Content::Merge(doc) = &self.loaded.content else { return false };
        if self.edited {
            let Some(text) = apply_in_text(&self.text, doc, index, &choice) else { return false };
            self.text = text;
            self.choices[index] = choice;
        } else {
            self.choices[index] = choice;
            self.text = editor_text(doc, &self.choices);
        }
        true
    }

    fn choose_all(&mut self, choice: Resolution) {
        for i in 0..self.choices.len() {
            if !self.edited || !self.is_resolved(i) {
                self.choose(i, choice.clone());
            }
        }
    }

    fn result(&self) -> Option<String> {
        let doc = self.doc()?;
        Some(file_text(doc, &self.choices, self.edited.then_some(self.text.as_str())))
    }
}

// ---------------------------------------------------------------- view

#[derive(Clone)]
enum Action {
    Save { path: String, text: String, expected: Option<Vec<u8>> },
    Take(String, Side),
    Delete(String),
    Restore(String, bool),
    Continue,
    Skip,
    Abort,
    ResetConflicts,
}

enum Ask {
    Run(Action),
    Close,
    Reset,
    Reload,
}

struct Done {
    message: String,
    resolved: Option<String>,
    restored: Option<String>,
}

fn run(repo: &Path, action: Action) -> GitResult<Done> {
    let done = |message: String, resolved: Option<String>| Done { message, resolved, restored: None };
    match action {
        Action::Save { path, text, expected } => {
            if std::fs::read(repo.join(&path)).ok() != expected {
                return Err(format!(
                    "{path} was changed on disk by someone else. Reload it before saving."
                ));
            }
            git::resolve_with_text(repo, &path, &text)?;
            Ok(done(format!("Resolved {path}"), Some(path)))
        }
        Action::Take(path, side) => {
            git::take_side(repo, &path, side)?;
            Ok(done(format!("Resolved {path}"), Some(path)))
        }
        Action::Delete(path) => {
            git::remove_conflicted(repo, &path)?;
            Ok(done(format!("Deleted {path}"), Some(path)))
        }
        Action::Restore(path, diff3) => {
            git::restore_conflict(repo, &path, diff3)?;
            Ok(Done {
                message: format!("Conflict markers restored in {path}"),
                resolved: None,
                restored: Some(path),
            })
        }
        Action::Continue | Action::Skip => {
            let before = git::operation_state(repo).map(|o| o.kind).unwrap_or("operation");
            let result = match action {
                Action::Skip => git::skip_operation(repo),
                _ => git::continue_operation(repo),
            };
            match (result, git::operation_state(repo)) {
                (Ok(_), None) => Ok(done(format!("The {before} is finished"), None)),
                (Ok(_), Some(_)) => Ok(done(format!("The {before} continues"), None)),
                // A rebase stopping on the next commit is not a failure.
                (Err(_), Some(state)) if state.unresolved > 0 => {
                    Ok(done("Stopped at the next conflicts".into(), None))
                }
                (Err(e), _) => Err(e),
            }
        }
        Action::Abort => {
            git::abort_operation(repo)?;
            Ok(done("Operation aborted".into(), None))
        }
        Action::ResetConflicts => {
            git::reset_conflicts(repo)?;
            Ok(done("Conflicted changes were reset".into(), None))
        }
    }
}

type Colors = (String, (bool, u64), Option<Vec<Spans>>, Option<Vec<Spans>>);

pub struct ConflictEditor {
    repo: PathBuf,
    ctx: egui::Context,
    list: Task<Listing>,
    data: Option<Result<Listing, String>>,
    selected: Option<String>,
    file: Task<LoadedFile>,
    /// Which path `file` is loading.
    loading: Option<String>,
    file_error: Option<String>,
    editors: HashMap<String, Editor>,
    /// Files resolved while the view was open, so they can be reopened.
    resolved: Vec<String>,
    coloring: Task<Colors>,
    action: Task<Done>,
    scroll_top: Option<usize>,
    scroll_result: Option<usize>,
    offset_x: f32,
    confirm: Option<Confirm<Ask>>,
    events: Events,
}

impl ConflictEditor {
    /// `path`: file to select first.
    pub fn new(repo: PathBuf, path: Option<String>, ctx: &egui::Context) -> Self {
        let mut view = Self {
            repo,
            ctx: ctx.clone(),
            list: Task::default(),
            data: None,
            selected: path,
            file: Task::default(),
            loading: None,
            file_error: None,
            editors: HashMap::new(),
            resolved: Vec::new(),
            coloring: Task::default(),
            action: Task::default(),
            scroll_top: None,
            scroll_result: None,
            offset_x: 0.0,
            confirm: None,
            events: Events::default(),
        };
        view.reload_list();
        view
    }

    fn reload_list(&mut self) {
        let repo = self.repo.clone();
        self.list.start(&self.ctx, move || listing(&repo));
    }

    fn reload_file(&mut self, path: String) {
        let repo = self.repo.clone();
        let wanted = path.clone();
        self.file_error = None;
        self.loading = Some(path);
        self.file.start(&self.ctx, move || load_file(&repo, &wanted));
    }

    fn select(&mut self, path: String) {
        self.selected = Some(path.clone());
        self.scroll_top = None;
        self.offset_x = 0.0;
        self.coloring.cancel();
        self.reload_file(path);
    }

    fn files(&self) -> &[ConflictFile] {
        match &self.data {
            Some(Ok(d)) => &d.files,
            _ => &[],
        }
    }

    fn editor(&self) -> Option<&Editor> {
        self.editors.get(self.selected.as_ref()?)
    }

    fn editor_mut(&mut self) -> Option<&mut Editor> {
        self.editors.get_mut(self.selected.as_ref()?)
    }

    fn poll(&mut self) {
        if let Some(result) = self.list.poll() {
            self.data = Some(result);
            let paths: Vec<String> = self.files().iter().map(|f| f.path.clone()).collect();
            // Drop state of files that are not conflicted any more.
            self.editors.retain(|p, _| paths.contains(p));
            self.resolved.retain(|p| !paths.contains(p));
            let keep = self.selected.clone().filter(|p| paths.contains(p));
            match keep {
                // Same file: keep the scroll position.
                Some(path) if self.editors.contains_key(&path) => self.reload_file(path),
                keep => match keep.or_else(|| paths.first().cloned()) {
                    Some(path) => self.select(path),
                    None => self.selected = None,
                },
            }
        }
        if let Some(result) = self.file.poll() {
            let path = self.loading.take().unwrap_or_default();
            match result {
                Ok(loaded) => {
                    let first = !self.editors.contains_key(&path);
                    match self.editors.get_mut(&path) {
                        Some(editor) if editor.loaded.working == loaded.working => {
                            editor.stale = false;
                        }
                        Some(editor) if editor.dirty() => editor.stale = true,
                        _ => {
                            self.editors.insert(path.clone(), Editor::new(loaded));
                        }
                    }
                    if first
                        && let Some(&row) = self.editors[&path].sides.headers.first()
                    {
                        self.scroll_top = Some(row);
                        self.scroll_to_result(0);
                    }
                }
                Err(e) => self.file_error = Some(e),
            }
        }
        if let Some(Ok((path, key, ours, theirs))) = self.coloring.poll()
            && let Some(editor) = self.editors.get_mut(&path)
        {
            editor.colors = Some((key, ours, theirs));
        }
        if let Some(result) = self.action.poll() {
            match result {
                Ok(done) => {
                    if let Some(path) = done.resolved {
                        self.editors.remove(&path);
                        if !self.resolved.contains(&path) {
                            self.resolved.push(path);
                        }
                    }
                    if let Some(path) = done.restored {
                        self.editors.remove(&path);
                        self.resolved.retain(|p| *p != path);
                        self.selected = Some(path);
                    }
                    self.events.toast(done.message);
                }
                Err(e) => self.events.error(e),
            }
            self.events.push(FeatureEvent::Changed);
            self.reload_list();
        }
    }

    fn colorize(&mut self, key: (bool, u64)) {
        let Some(path) = self.selected.clone() else { return };
        let Some(editor) = self.editors.get(&path) else { return };
        if self.coloring.running()
            || editor.doc().is_none()
            || editor.colors.as_ref().is_some_and(|c| c.0 == key)
        {
            return;
        }
        let (ours, theirs) = (editor.sides.ours.clone(), editor.sides.theirs.clone());
        let dark = key.0;
        self.coloring.start(&self.ctx, move || {
            let a = highlight::highlight(&path, &ours, dark);
            let b = highlight::highlight(&path, &theirs, dark);
            Ok((path, key, a, b))
        });
    }

    fn start(&mut self, action: Action) {
        if self.action.running() {
            return;
        }
        let repo = self.repo.clone();
        self.action.start(&self.ctx, move || run(&repo, action));
    }

    fn save(&mut self) {
        if self.action.running() {
            return;
        }
        let Some(path) = self.selected.clone() else { return };
        let Some(editor) = self.editors.get(&path) else { return };
        let Some(text) = editor.result() else { return };
        let expected = editor.loaded.working.clone();
        let markers = git::has_conflict_markers(&text);
        let action = Action::Save { path, text, expected };
        if markers {
            self.confirm = Some(Confirm {
                title: "Conflict markers are still there".into(),
                body: "The result contains <<<<<<< / >>>>>>> lines. Stage it anyway?".into(),
                button: "Stage with markers".into(),
                destructive: true,
                action: Ask::Run(action),
            });
        } else {
            self.start(action);
        }
    }

    fn scroll_to_result(&mut self, index: usize) {
        self.scroll_result = self.editor().and_then(|e| {
            Some(result_line(e.doc()?, &e.choices, &e.text, e.edited, index))
        });
    }

    fn go(&mut self, forward: bool) {
        let Some(editor) = self.editor_mut() else { return };
        let count = editor.choices.len();
        if count == 0 {
            return;
        }
        let step = if forward { 1 } else { count - 1 };
        // Prefer the next conflict that is still open.
        let mut index = (editor.current + step) % count;
        for _ in 0..count {
            if !editor.is_resolved(index) {
                break;
            }
            index = (index + step) % count;
        }
        if editor.is_resolved(index) {
            index = (editor.current + step) % count;
        }
        editor.current = index;
        let row = editor.sides.headers.get(index).copied();
        self.scroll_top = row;
        self.scroll_to_result(index);
    }

    fn close(&mut self) {
        if self.editors.values().any(Editor::dirty) {
            self.confirm = Some(Confirm {
                title: "Close without saving?".into(),
                body: "Your choices in unsaved files will be lost.".into(),
                button: "Close".into(),
                destructive: true,
                action: Ask::Close,
            });
        } else {
            self.events.push(FeatureEvent::Close);
        }
    }

    fn keys(&mut self, ctx: &egui::Context) {
        if self.confirm.is_some() {
            return;
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::S)) {
            self.save();
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::SHIFT, Key::F7)) {
            self.go(false);
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::F7)) {
            self.go(true);
        }
        if common::escape(ctx) {
            self.close();
        }
    }

    fn header(&mut self, ui: &mut egui::Ui) {
        let title = "Resolve conflicts";
        let context = match &self.data {
            Some(Ok(d)) => {
                let step = d.operation.as_ref().map_or(String::new(), |o| match o.step {
                    Some((at, total)) => format!("{} {at}/{total}  ·  ", o.kind),
                    None => format!("{}  ·  ", o.kind),
                });
                format!("{step}{} file(s) left", d.files.len())
            }
            _ => String::new(),
        };
        let busy = self.action.running();
        let editor = self.editor().filter(|e| e.doc().is_some());
        let has_editor = editor.is_some();
        let has_hunks = editor.is_some_and(|e| !e.choices.is_empty());
        let selected = self.selected.clone();
        let mut ask = None;
        let mut go = None;
        let mut all = None;
        let mut save = false;
        let close = common::header(ui, title, &context, true, |ui| {
            save = common::primary(ui, has_editor && !busy, "Save & stage")
                .on_hover_text("Ctrl+S")
                .clicked();
            if let Some(path) = &selected {
                ui.add_enabled_ui(!busy, |ui| {
                    ui.menu_button("File", |ui| {
                        if ui.button("Use whole file: ours").clicked() {
                            ask = Some(Action::Take(path.clone(), Side::Ours));
                        }
                        if ui.button("Use whole file: theirs").clicked() {
                            ask = Some(Action::Take(path.clone(), Side::Theirs));
                        }
                        ui.separator();
                        if ui.button("Restore conflict markers").clicked() {
                            ask = Some(Action::Restore(path.clone(), false));
                        }
                        if ui.button("Restore markers with common base").clicked() {
                            ask = Some(Action::Restore(path.clone(), true));
                        }
                    });
                });
            }
            ui.separator();
            if common::button(ui, has_hunks, "Next").on_hover_text("F7").clicked() {
                go = Some(true);
            }
            if common::button(ui, has_hunks, "Prev").on_hover_text("Shift+F7").clicked() {
                go = Some(false);
            }
            ui.separator();
            if common::button(ui, has_hunks, "All theirs").clicked() {
                all = Some(Resolution::Theirs);
            }
            if common::button(ui, has_hunks, "All ours").clicked() {
                all = Some(Resolution::Ours);
            }
            if busy {
                ui.spinner();
            }
        });
        if save {
            self.save();
        }
        if let Some(forward) = go {
            self.go(forward);
        }
        if let Some(choice) = all
            && let Some(editor) = self.editor_mut()
        {
            editor.choose_all(choice);
        }
        if let Some(action) = ask {
            let (title, body, button) = match &action {
                Action::Restore(path, _) => (
                    "Restore conflict markers?",
                    format!("All edits in {path} are discarded and the conflict is recreated."),
                    "Restore",
                ),
                _ => (
                    "Replace the whole file?",
                    "The chosen version is written and staged. Changes from the other side and \
                     your edits in this file are discarded."
                        .to_string(),
                    "Use this version",
                ),
            };
            self.confirm = Some(Confirm {
                title: title.into(),
                body,
                button: button.into(),
                destructive: true,
                action: Ask::Run(action),
            });
        }
        if close {
            self.close();
        }
    }

    fn file_list(&mut self, ui: &mut egui::Ui) {
        let p = Palette::of(ui);
        let mut pick = None;
        let mut reopen = None;
        let files = self.files();
        let total = files.len() + self.resolved.len();
        egui::ScrollArea::vertical().auto_shrink([false, false]).show_rows(
            ui,
            40.0,
            total,
            |ui, range| {
                for i in range {
                    let (rect, response) =
                        ui.allocate_exact_size(vec2(ui.available_width(), 40.0), Sense::click());
                    let response = response.pointer();
                    let file = files.get(i);
                    let path = file.map_or_else(
                        || self.resolved[i - files.len()].as_str(),
                        |f| f.path.as_str(),
                    );
                    let selected = file.is_some() && self.selected.as_deref() == Some(path);
                    if selected {
                        ui.painter().rect_filled(rect, Radius::MD, p.selected);
                    } else if response.hovered() {
                        ui.painter().rect_filled(rect, Radius::MD, p.hover);
                    }
                    let (dir, name) = widgets::split_path(path);
                    let dirty = self.editors.get(path).is_some_and(Editor::dirty);
                    let (status, color) = match file {
                        Some(f) if dirty => (format!("{} · edited", f.kind.label()), p.modified),
                        Some(f) => (f.kind.label().to_string(), p.conflict),
                        None => ("resolved · click to reopen".to_string(), p.added),
                    };
                    let width = rect.width() - 28.0;
                    ui.painter().circle_filled(pos2(rect.left() + 11.0, rect.top() + 13.0), 3.5, color);
                    widgets::text_line(
                        ui.painter(),
                        pos2(rect.left() + 22.0, rect.top() + 13.0),
                        width,
                        &[
                            (name, FontId::proportional(TextSize::MD), p.text),
                            ("  ", FontId::proportional(TextSize::XS), p.text_dim),
                            (dir, FontId::proportional(TextSize::XS), p.text_dim),
                        ],
                    );
                    widgets::text_line(
                        ui.painter(),
                        pos2(rect.left() + 22.0, rect.top() + 29.0),
                        width,
                        &[(&status, FontId::proportional(TextSize::XS), color)],
                    );
                    if response.on_hover_text(path).clicked() {
                        match file {
                            Some(_) => pick = Some(path.to_string()),
                            None => reopen = Some(path.to_string()),
                        }
                    }
                }
            },
        );
        if let Some(path) = pick {
            self.select(path);
        }
        if let Some(path) = reopen {
            self.confirm = Some(Confirm {
                title: "Reopen this conflict?".into(),
                body: format!("The resolution of {path} is discarded and the markers come back."),
                button: "Reopen".into(),
                destructive: true,
                action: Ask::Run(Action::Restore(path, false)),
            });
        }
    }

    /// Shown when no file is in conflict any more.
    fn finished(&mut self, ui: &mut egui::Ui) {
        let p = Palette::of(ui);
        let Some(Ok(data)) = &self.data else { return };
        let busy = self.action.running();
        let mut action = None;
        let mut close = false;
        ui.vertical_centered(|ui| {
            ui.add_space((ui.available_height() * 0.25).min(140.0));
            ui.label(RichText::new("All conflicts are resolved").font(semibold(TextSize::XL)));
            ui.add_space(Space::SM);
            if !data.leftovers.is_empty() {
                let text = format!(
                    "Warning: staged files still contain conflict markers:\n{}",
                    data.leftovers.join("\n")
                );
                ui.label(RichText::new(text).color(p.deleted));
                ui.add_space(Space::SM);
            }
            match &data.operation {
                Some(op) => {
                    let step = op.step.map_or(String::new(), |(a, b)| format!(" (commit {a}/{b})"));
                    let label = if op.kind == "merge" {
                        "Commit the merge".to_string()
                    } else {
                        format!("Continue {}{step}", op.kind)
                    };
                    if let Some(message) = &op.message {
                        let first = message.lines().next().unwrap_or_default();
                        ui.label(RichText::new(first).color(p.text_dim));
                        ui.add_space(Space::SM);
                    }
                    if common::primary(ui, !busy, &label).clicked() {
                        action = Some(Action::Continue);
                    }
                    if op.kind != "merge" && common::button(ui, !busy, "Skip this commit").clicked() {
                        action = Some(Action::Skip);
                    }
                    if common::button(ui, !busy, &format!("Abort {}", op.kind)).clicked() {
                        action = Some(Action::Abort);
                    }
                }
                None => {
                    let text = "Review the staged changes and commit when you are ready.";
                    ui.label(RichText::new(text).color(p.text_dim));
                    ui.add_space(Space::SM);
                    close = common::primary(ui, true, "Back to the graph").clicked();
                }
            }
        });
        if close {
            self.events.push(FeatureEvent::Close);
        }
        match action {
            Some(a @ Action::Continue) => self.start(a),
            Some(a) => {
                let title = match a {
                    Action::Skip => "Skip this commit?",
                    _ => "Abort the operation?",
                };
                self.confirm = Some(Confirm {
                    title: title.into(),
                    body: "The resolutions made for it are thrown away.".into(),
                    button: "Yes".into(),
                    destructive: true,
                    action: Ask::Run(a),
                });
            }
            None => {}
        }
    }

    fn whole_file(&mut self, ui: &mut egui::Ui) {
        let p = Palette::of(ui);
        let Some(Ok(data)) = &self.data else { return };
        let labels = data.labels.clone();
        let busy = self.action.running();
        let in_operation = data.operation.is_some();
        let Some(editor) = self.editor() else { return };
        let Content::Whole { reason, preview, preview_title } = &editor.loaded.content else {
            return;
        };
        let file = &editor.loaded.file;
        let path = file.path.clone();
        let mut action = None;
        ui.vertical_centered(|ui| {
            ui.add_space(Space::XL);
            ui.label(RichText::new(&path).font(semibold(TextSize::LG)));
            ui.label(RichText::new(reason).color(p.text_dim));
            ui.add_space(Space::MD);
            for (side, has, name, label) in [
                (Side::Ours, file.has_ours, "ours", &labels.ours),
                (Side::Theirs, file.has_theirs, "theirs", &labels.theirs),
            ] {
                let text = if has {
                    format!("Keep {name}  ({label})")
                } else {
                    format!("Accept deletion by {name}  ({label})")
                };
                if ui
                    .add_enabled(!busy, egui::Button::new(text).min_size(vec2(360.0, 30.0)))
                    .clicked()
                {
                    action = Some(Action::Take(path.clone(), side));
                }
            }
            if file.has_ours && file.has_theirs || !(file.has_ours || file.has_theirs) {
                if ui
                    .add_enabled(!busy, egui::Button::new("Delete the file").min_size(vec2(360.0, 30.0)))
                    .clicked()
                {
                    action = Some(Action::Delete(path.clone()));
                }
            }
            if !in_operation {
                ui.add_space(Space::XS);
                if ui.small_button("Reset all conflicted changes").clicked() {
                    action = Some(Action::ResetConflicts);
                }
            }
        });
        if !preview.is_empty() {
            ui.add_space(Space::MD);
            common::banner(ui, p.accent, |ui| {
                ui.label(RichText::new(*preview_title).font(semibold(TextSize::SM)));
            });
            egui::ScrollArea::vertical().auto_shrink([false, false]).show_rows(
                ui,
                code::ROW,
                preview.len(),
                |ui, range| {
                    for i in range {
                        let (rect, _) = ui.allocate_exact_size(
                            vec2(ui.available_width(), code::ROW),
                            Sense::hover(),
                        );
                        code::number(ui, pos2(rect.left() + 44.0, rect.center().y), i as u32 + 1);
                        let mut area = rect;
                        area.min.x += 54.0;
                        let job = code::line_job(&preview[i], None, &[], p.text, p.text);
                        code::paint(ui, area, 0.0, job);
                    }
                },
            );
        }
        if let Some(action) = action {
            match action {
                Action::ResetConflicts => {
                    self.confirm = Some(Confirm {
                        title: "Reset conflicted changes?".into(),
                        body: "All files touched by the conflicting apply go back to HEAD.".into(),
                        button: "Reset".into(),
                        destructive: true,
                        action: Ask::Run(action),
                    });
                }
                action => self.start(action),
            }
        }
    }

    /// The "ours | theirs" panes.
    fn versions(&mut self, ui: &mut egui::Ui, labels: &SideLabels) {
        let p = Palette::of(ui);
        let Some(path) = self.selected.clone() else { return };
        let Some(editor) = self.editors.get(&path) else { return };
        let width = ui.available_width();
        let half = (width / 2.0).floor();
        let (title, _) = ui.allocate_exact_size(vec2(width, 26.0), Sense::hover());
        ui.painter().rect_filled(title, 0.0, p.panel_bg);
        for (x, name, label, color) in [
            (title.left(), "OURS", &labels.ours, p.added),
            (title.left() + half, "THEIRS", &labels.theirs, p.accent),
        ] {
            ui.painter().circle_filled(pos2(x + 12.0, title.center().y), 4.0, color);
            widgets::text_line(
                ui.painter(),
                pos2(x + 22.0, title.center().y),
                half - 30.0,
                &[
                    (name, semibold(TextSize::SM), color),
                    ("   ", semibold(TextSize::SM), color),
                    (label, FontId::proportional(TextSize::SM), p.text),
                ],
            );
        }
        let cw = code::char_width(ui);
        let gutter = cw * 5.0 + 10.0;
        let longest = editor
            .sides
            .ours
            .iter()
            .chain(&editor.sides.theirs)
            .map(|l| l.len().min(code::MAX_COLUMNS))
            .max()
            .unwrap_or(0);
        let visible = half - gutter - 8.0;
        let max_x = longest as f32 * cw + 40.0 - visible;
        code::scroll_x(ui, ui.available_rect_before_wrap(), &mut self.offset_x, max_x);

        let height = ui.available_height() - if max_x > 0.0 { 10.0 } else { 0.0 };
        let mut area = egui::ScrollArea::vertical()
            .id_salt(("merge-versions", &path))
            .max_height(height)
            .auto_shrink([false, false]);
        if let Some(row) = self.scroll_top.take() {
            area = area.vertical_scroll_offset((row as f32 * code::ROW - code::ROW * 3.0).max(0.0));
        }
        let rows = &editor.sides.rows;
        let offset = self.offset_x;
        let mut chosen = None;
        area.show_viewport(ui, |ui, viewport| {
            ui.set_height(rows.len() as f32 * code::ROW);
            ui.set_width(width);
            let origin = ui.max_rect().min;
            let first = (viewport.min.y / code::ROW).max(0.0) as usize;
            let last = ((viewport.max.y / code::ROW).ceil() as usize).min(rows.len());
            for i in first..last {
                let rect = Rect::from_min_size(
                    pos2(origin.x, origin.y + i as f32 * code::ROW),
                    vec2(width, code::ROW),
                );
                match rows[i] {
                    MergeRow::Header(index) => {
                        let resolved = editor.is_resolved(index);
                        let tint = if resolved { p.added } else { p.conflict };
                        ui.painter().rect_filled(rect, 0.0, tint.gamma_multiply(0.16));
                        if editor.current == index {
                            let bar = Rect::from_min_size(rect.min, vec2(3.0, rect.height()));
                            ui.painter().rect_filled(bar, 0.0, p.accent);
                        }
                        let choice = &editor.choices[index];
                        let state = match choice {
                            _ if !resolved => "unresolved",
                            _ if editor.edited => "resolved",
                            Resolution::Ours => "using ours",
                            Resolution::Theirs => "using theirs",
                            Resolution::Base => "using base",
                            Resolution::Both => "both, ours first",
                            Resolution::BothTheirsFirst => "both, theirs first",
                            _ => "edited",
                        };
                        ui.painter().text(
                            pos2(rect.left() + 10.0, rect.center().y),
                            egui::Align2::LEFT_CENTER,
                            format!("Conflict {} of {}  ·  {state}", index + 1, editor.choices.len()),
                            semibold(TextSize::SM),
                            tint,
                        );
                        let buttons = Rect::from_min_max(
                            pos2(rect.left() + 230.0, rect.top()),
                            pos2(rect.right() - 8.0, rect.bottom()),
                        );
                        let builder = UiBuilder::new()
                            .id_salt(("conflict", index))
                            .max_rect(buttons)
                            .layout(egui::Layout::left_to_right(egui::Align::Center));
                        let mut ui = ui.new_child(builder);
                        ui.spacing_mut().button_padding = vec2(8.0, 0.0);
                        ui.spacing_mut().interact_size.y = code::ROW - 2.0;
                        // A choice can be changed until the text is edited by hand.
                        let open = !editor.edited || !resolved;
                        let mut option = |ui: &mut egui::Ui, text: &str, value: Resolution| {
                            let button = egui::Button::new(RichText::new(text).size(TextSize::SM))
                                .selected(!editor.edited && *choice == value);
                            let response = ui
                                .add_enabled(open, button)
                                .on_disabled_hover_text("Edited by hand: use \"Reset result\"");
                            if response.clicked() {
                                chosen = Some((index, value));
                            }
                            response
                        };
                        option(&mut ui, "Ours", Resolution::Ours);
                        option(&mut ui, "Theirs", Resolution::Theirs);
                        option(&mut ui, "Both", Resolution::Both);
                        option(&mut ui, "Both (theirs first)", Resolution::BothTheirsFirst);
                        let base = editor.doc().and_then(|d| d.hunks().nth(index)?.base.clone());
                        if let Some(base) = base {
                            option(&mut ui, "Base", Resolution::Base)
                                .on_hover_text(if base.is_empty() { "(empty)" } else { &base });
                        }
                        if !editor.edited && resolved {
                            option(&mut ui, "Undo", Resolution::Unresolved);
                        }
                    }
                    MergeRow::Lines { ours, theirs, conflict } => {
                        let (a, b) = rect.split_left_right_at_x(rect.left() + half);
                        let colors = editor.colors.as_ref();
                        for (area, line, lines, spans, tint) in [
                            (a, ours, &editor.sides.ours, colors.and_then(|c| c.1.as_ref()), p.added),
                            (b, theirs, &editor.sides.theirs, colors.and_then(|c| c.2.as_ref()), p.accent),
                        ] {
                            let Some(line) = line else {
                                ui.painter().rect_filled(area, 0.0, p.panel_bg);
                                continue;
                            };
                            if conflict.is_some() {
                                ui.painter().rect_filled(area, 0.0, tint.gamma_multiply(0.13));
                            }
                            let y = area.center().y;
                            code::number(ui, pos2(area.left() + gutter - 6.0, y), line as u32 + 1);
                            let mut text = area;
                            text.min.x += gutter;
                            let spans = spans.and_then(|s| s.get(line));
                            let job = code::line_job(&lines[line], spans, &[], p.text, p.text);
                            code::paint(ui, text, offset, job);
                        }
                        let line = egui::Stroke::new(1.0, p.border);
                        ui.painter().vline(b.left(), rect.y_range(), line);
                    }
                }
            }
        });
        code::scrollbar_x(ui, &mut self.offset_x, max_x, visible);
        if let Some((index, value)) = chosen
            && let Some(editor) = self.editors.get_mut(&path)
        {
            editor.current = index;
            editor.choose(index, value);
            self.scroll_to_result(index);
        }
    }

    fn result(&mut self, ui: &mut egui::Ui) {
        let p = Palette::of(ui);
        let scroll = self.scroll_result.take();
        let Some(path) = self.selected.clone() else { return };
        let Some(editor) = self.editors.get_mut(&path) else { return };
        let Some(doc) = editor.doc() else { return };
        let open = (0..editor.choices.len()).filter(|&i| !editor.is_resolved(i)).count();
        let crlf = doc.crlf;
        let markers = git::has_conflict_markers(&editor.text);
        let mut reset = false;
        egui::Frame::new()
            .fill(p.panel_bg)
            .inner_margin(egui::Margin::symmetric(10, 3))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("RESULT").font(semibold(TextSize::SM)));
                    let (text, color) = if open > 0 {
                        (format!("{open} conflict(s) left"), p.conflict)
                    } else if markers {
                        ("conflict markers left in the text".to_string(), p.deleted)
                    } else {
                        ("ready to save".to_string(), p.added)
                    };
                    ui.label(RichText::new(text).color(color));
                    let eol = if crlf { "CRLF" } else { "LF" };
                    ui.label(RichText::new(eol).color(p.text_dim).size(TextSize::XS));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        reset = common::button(ui, editor.dirty(), "Reset result").clicked();
                        if editor.edited {
                            ui.label(RichText::new("edited by hand").color(p.modified));
                        }
                    });
                });
            });
        common::separator(ui);

        let font = code::font();
        let row = ui.fonts_mut(|f| f.row_height(&font));
        let editable = editor.text.len() <= MAX_EDITABLE;
        if !editable {
            common::banner(ui, p.modified, |ui| {
                ui.label("Too large to edit here: use the buttons, then adjust in your editor.");
            });
        }
        let mut area = egui::ScrollArea::both()
            .id_salt(("merge-result", &path))
            .auto_shrink([false, false]);
        if let Some(line) = scroll {
            area = area.vertical_scroll_offset((line as f32 * row - row * 3.0).max(0.0));
        }
        let mut changed = false;
        egui::Frame::new().fill(p.bg).show(ui, |ui| {
            if editable {
                let mut layouter =
                    |ui: &egui::Ui, text: &dyn egui::TextBuffer, _wrap: f32| {
                        let job = result_job(text.as_str(), &p);
                        ui.fonts_mut(|f| f.layout_job(job))
                    };
                area.show(ui, |ui| {
                    let edit = egui::TextEdit::multiline(&mut editor.text)
                        .code_editor()
                        .frame(egui::Frame::new().inner_margin(egui::Margin::symmetric(8, 0)))
                        .desired_width(f32::INFINITY)
                        .layouter(&mut layouter);
                    changed = ui.add_sized(ui.available_size(), edit).changed();
                });
            } else {
                let lines: Vec<&str> = editor.text.split_terminator('\n').collect();
                area.show_rows(ui, code::ROW, lines.len(), |ui, range| {
                    for line in &lines[range] {
                        let (rect, _) = ui.allocate_exact_size(
                            vec2(ui.available_width(), code::ROW),
                            Sense::hover(),
                        );
                        let job = code::line_job(line, None, &[], p.text, p.text);
                        code::paint(ui, rect, 0.0, job);
                    }
                });
            }
        });
        if changed {
            editor.edited = true;
        }
        if reset {
            self.confirm = Some(Confirm {
                title: "Reset the result?".into(),
                body: "All choices and manual edits of this file are forgotten.".into(),
                button: "Reset".into(),
                destructive: true,
                action: Ask::Reset,
            });
        }
    }

    fn body(&mut self, ui: &mut egui::Ui) {
        let p = Palette::of(ui);
        let (labels, swapped) = match &self.data {
            None => return common::loading(ui),
            Some(Err(e)) => return widgets::empty_state(ui, "Could not read the conflicts", e),
            Some(Ok(d)) => (d.labels.clone(), d.labels.swapped),
        };
        if self.files().is_empty() {
            return self.finished(ui);
        }
        egui::Panel::left("conflict-files")
            .resizable(true)
            .default_size(230.0)
            .size_range(150.0..=420.0)
            .frame(egui::Frame::new().fill(p.panel_bg).inner_margin(6))
            .show(ui, |ui| self.file_list(ui));
        egui::CentralPanel::no_frame().show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            if swapped {
                common::banner(ui, p.modified, |ui| {
                    ui.label("Rebasing: \"ours\" is the target branch, \"theirs\" is your commit.");
                });
            }
            if let Some(e) = &self.file_error {
                return widgets::empty_state(ui, "Could not open the file", e);
            }
            let Some(editor) = self.editor() else { return common::loading(ui) };
            let (stale, whole, no_hunks) =
                (editor.stale, editor.doc().is_none(), editor.choices.is_empty());
            if stale {
                let mut reload = false;
                common::banner(ui, p.deleted, |ui| {
                    ui.label("This file changed on disk since you started.");
                    reload = ui.button("Reload (drops your choices)").clicked();
                });
                if reload {
                    self.confirm = Some(Confirm {
                        title: "Reload the file?".into(),
                        body: "Your choices and edits for this file are dropped.".into(),
                        button: "Reload".into(),
                        destructive: true,
                        action: Ask::Reload,
                    });
                }
            }
            if whole {
                return self.whole_file(ui);
            }
            if no_hunks {
                common::banner(ui, p.accent, |ui| {
                    ui.label(
                        "No conflict markers in this file. Review it and press Save & stage, or \
                         restore the markers from the File menu.",
                    );
                });
                return self.result(ui);
            }
            let height = ui.available_height();
            egui::Panel::top("conflict-versions")
                .resizable(true)
                .default_size(height * 0.55)
                .size_range(90.0..=(height - 90.0).max(100.0))
                .frame(egui::Frame::new().fill(p.bg))
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    self.versions(ui, &labels);
                    ui.allocate_space(ui.available_size());
                });
            egui::CentralPanel::no_frame().show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                self.result(ui);
            });
        });
    }
}

/// The result with conflict regions tinted.
fn result_job(text: &str, p: &Palette) -> LayoutJob {
    let mut job = LayoutJob::default();
    job.wrap.max_width = f32::INFINITY;
    let mut side = None;
    for line in text.split_inclusive('\n') {
        let mut format = TextFormat::simple(code::font(), p.text);
        let marker = ["<<<<<<<", "|||||||", "=======", ">>>>>>>"]
            .iter()
            .position(|m| line.starts_with(m));
        match marker {
            Some(0) => side = Some(p.added),
            Some(1) if side.is_some() => side = Some(p.text_dim),
            Some(2) if side.is_some() => side = Some(p.accent),
            _ => {}
        }
        if let Some(color) = side {
            let strength = if marker.is_some() { 0.32 } else { 0.13 };
            format.background = color.gamma_multiply(strength);
        }
        if marker == Some(3) {
            side = None;
        }
        job.append(line, 0.0, format);
    }
    job
}

impl Feature for ConflictEditor {
    fn show(&mut self, ui: &mut egui::Ui) -> FeatureEvent {
        let ctx = ui.ctx().clone();
        self.poll();
        self.colorize((ui.visuals().dark_mode, crate::theme::theme_revision(&ctx)));
        self.keys(&ctx);
        let p = Palette::of(ui);
        ui.painter().rect_filled(ui.available_rect_before_wrap(), 0.0, p.bg);
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            self.header(ui);
            self.body(ui);
        });
        match common::confirm(&ctx, &mut self.confirm) {
            Some(Ask::Run(action)) => self.start(action),
            Some(Ask::Close) => self.events.push(FeatureEvent::Close),
            Some(Ask::Reset) => {
                if let Some(path) = self.selected.clone()
                    && let Some(editor) = self.editors.remove(&path)
                {
                    self.editors.insert(path, Editor::new(editor.loaded));
                }
            }
            Some(Ask::Reload) => {
                if let Some(path) = self.selected.clone() {
                    self.editors.remove(&path);
                    self.reload_file(path);
                }
            }
            None => {}
        }
        self.events.next(&ctx)
    }

    fn refresh(&mut self) {
        if !self.action.running() {
            self.reload_list();
        }
    }

    fn has_unsaved_work(&self) -> bool {
        self.editors.values().any(Editor::dirty)
    }
}

#[cfg(test)]
impl ConflictEditor {
    pub(super) fn idle(&self) -> bool {
        !self.list.running()
            && !self.file.running()
            && !self.action.running()
            && !self.coloring.running()
    }

    pub(super) fn selected(&self) -> Option<&str> {
        self.selected.as_deref()
    }

    pub(super) fn remaining(&self) -> usize {
        self.files().len()
    }

    pub(super) fn choose_current(&mut self, choice: Resolution) {
        if let Some(editor) = self.editor_mut() {
            editor.choose_all(choice);
        }
    }

    pub(super) fn save_current(&mut self) {
        self.save();
    }

    pub(super) fn asking(&self) -> bool {
        self.confirm.is_some()
    }

    pub(super) fn continue_now(&mut self) {
        self.start(Action::Continue);
    }
}
