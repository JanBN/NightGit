//! Interactive rebase: reorder, reword, squash, fixup and drop commits.
use crate::ui::widgets::Pointer as _;
use crate::theme::{Radius, Space, TextSize};
use super::common::{self, Confirm, Events, Task};
use super::{ConflictEditor, Feature, FeatureEvent};
use crate::git::{
    self, GitResult, OperationState, RebaseAction, RebaseCommit, RebaseOutcome, RebaseStep,
};
use crate::theme::Palette;
use crate::ui::fonts::semibold;
use crate::ui::widgets;
use egui::{FontId, Key, Modifiers, Rect, RichText, Sense, UiBuilder, pos2, vec2};
use std::path::{Path, PathBuf};

const ROW: f32 = 34.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    Pick,
    Reword,
    Squash,
    Fixup,
    Drop,
}

const KINDS: [(Kind, &str, Key, &str); 5] = [
    (Kind::Pick, "Pick", Key::P, "Keep the commit"),
    (Kind::Reword, "Reword", Key::R, "Keep the changes, edit the message"),
    (Kind::Squash, "Squash", Key::S, "Meld into the commit above, keep both messages"),
    (Kind::Fixup, "Fixup", Key::F, "Meld into the commit above, drop this message"),
    (Kind::Drop, "Drop", Key::D, "Remove the commit and its changes"),
];

#[derive(Clone)]
pub(super) struct Item {
    pub commit: RebaseCommit,
    pub kind: Kind,
    /// New message for reword, or for a squash with `custom`.
    pub message: String,
    /// Squash with a message typed by the user.
    pub custom: bool,
}

impl Item {
    pub fn new(commit: RebaseCommit) -> Self {
        let message = commit.message.clone();
        Self { commit, kind: Kind::Pick, message, custom: false }
    }
}

pub(super) fn steps(items: &[Item]) -> Vec<RebaseStep> {
    items
        .iter()
        .map(|item| RebaseStep {
            hash: item.commit.hash.clone(),
            action: match item.kind {
                Kind::Pick => RebaseAction::Pick,
                Kind::Reword => RebaseAction::Reword(item.message.clone()),
                Kind::Squash => {
                    RebaseAction::Squash(item.custom.then(|| item.message.clone()))
                }
                Kind::Fixup => RebaseAction::Fixup,
                Kind::Drop => RebaseAction::Drop,
            },
        })
        .collect()
}

/// Why the plan cannot run.
pub(super) fn problem(items: &[Item]) -> Option<&'static str> {
    let first = items.iter().find(|i| i.kind != Kind::Drop);
    if first.is_some_and(|i| matches!(i.kind, Kind::Squash | Kind::Fixup)) {
        return Some("The first commit has nothing above it to be melded into.");
    }
    let empty = items.iter().any(|i| {
        (i.kind == Kind::Reword || i.kind == Kind::Squash && i.custom)
            && i.message.trim().is_empty()
    });
    empty.then_some("A commit message cannot be empty.")
}

/// (commits that get a new identity or disappear, how many of those are pushed).
/// `original` is the order before editing.
pub(super) fn rewritten(items: &[Item], original: &[String]) -> (usize, usize) {
    let first = items
        .iter()
        .enumerate()
        .position(|(i, item)| item.kind != Kind::Pick || original.get(i) != Some(&item.commit.hash));
    let Some(first) = first else { return (0, 0) };
    let kept: &[String] = &original[..first.min(original.len())];
    let touched = items.iter().filter(|i| !kept.contains(&i.commit.hash));
    (touched.clone().count(), touched.filter(|i| i.commit.pushed).count())
}

/// Move the item at `from` so that it ends up before the item now at `before`.
pub(super) fn move_item<T>(items: &mut Vec<T>, from: usize, before: usize) -> usize {
    if from >= items.len() {
        return from;
    }
    let item = items.remove(from);
    let to = if before > from { before - 1 } else { before }.min(items.len());
    items.insert(to, item);
    to
}

/// Both messages of a squash, as git would combine them.
fn combined(items: &[Item], index: usize) -> String {
    let mut start = index;
    while start > 0 && matches!(items[start].kind, Kind::Squash | Kind::Fixup | Kind::Drop) {
        start -= 1;
    }
    items[start..=index]
        .iter()
        .enumerate()
        .filter(|(i, item)| *i == 0 || item.kind == Kind::Squash)
        .map(|(_, item)| item.commit.message.trim_end())
        .collect::<Vec<_>>()
        .join("\n\n")
}

struct Loaded {
    commits: GitResult<Vec<RebaseCommit>>,
    operation: Option<OperationState>,
    /// Tracked files with uncommitted changes.
    dirty: usize,
    conflicted: Vec<String>,
}

fn load(repo: &Path, base: &str) -> GitResult<Loaded> {
    let status = git::status(repo)?;
    let tracked = status
        .unstaged
        .iter()
        .filter(|c| c.kind != crate::model::ChangeKind::Untracked)
        .chain(&status.staged);
    Ok(Loaded {
        commits: git::rebase_commits(repo, base),
        operation: git::operation_state(repo),
        dirty: tracked.count(),
        conflicted: status
            .unstaged
            .iter()
            .filter(|c| c.kind == crate::model::ChangeKind::Conflicted)
            .map(|c| c.path.clone())
            .collect(),
    })
}

#[derive(Clone)]
enum Action {
    Start(Vec<RebaseStep>, bool),
    Continue,
    Skip,
    Abort,
    /// Leave the editor, throwing the plan away.
    Close,
}

enum Done {
    Started(RebaseOutcome),
    Operation(String),
}

fn run(repo: &Path, base: &str, action: Action) -> GitResult<Done> {
    match action {
        Action::Start(steps, autostash) => {
            git::rebase_interactive(repo, base, &steps, autostash).map(Done::Started)
        }
        Action::Continue | Action::Skip => {
            let result = match action {
                Action::Skip => git::skip_operation(repo),
                _ => git::continue_operation(repo),
            };
            match result {
                Ok(m) => Ok(Done::Operation(m)),
                // Stopping again on the next commit is part of the process.
                Err(_) if git::operation_state(repo).is_some_and(|o| o.unresolved > 0) => {
                    Ok(Done::Operation("Stopped at the next conflicts".into()))
                }
                Err(e) => Err(e),
            }
        }
        Action::Abort => git::abort_operation(repo).map(|_| Done::Operation(String::new())),
        // Handled by the view itself.
        Action::Close => Ok(Done::Operation(String::new())),
    }
}

pub struct RebaseEditor {
    repo: PathBuf,
    base: String,
    ctx: egui::Context,
    load: Task<Loaded>,
    data: Option<Result<Loaded, String>>,
    items: Vec<Item>,
    original: Vec<String>,
    selected: usize,
    dragging: Option<usize>,
    autostash: bool,
    action: Task<Done>,
    /// Which action is running or ran last.
    last: Option<&'static str>,
    /// git's explanation of the current stop.
    note: String,
    /// The autostash could not be applied.
    stash_conflicts: Vec<String>,
    scroll_to: bool,
    confirm: Option<Confirm<Action>>,
    events: Events,
}

impl RebaseEditor {
    /// Interactive rebase of `base..HEAD`.
    pub fn new(repo: PathBuf, base: String, ctx: &egui::Context) -> Self {
        let mut view = Self {
            repo,
            base,
            ctx: ctx.clone(),
            load: Task::default(),
            data: None,
            items: Vec::new(),
            original: Vec::new(),
            selected: 0,
            dragging: None,
            autostash: true,
            action: Task::default(),
            last: None,
            note: String::new(),
            stash_conflicts: Vec::new(),
            scroll_to: false,
            confirm: None,
            events: Events::default(),
        };
        view.reload();
        view
    }

    fn reload(&mut self) {
        let (repo, base) = (self.repo.clone(), self.base.clone());
        self.load.start(&self.ctx, move || load(&repo, &base));
    }

    fn in_progress(&self) -> Option<&OperationState> {
        match &self.data {
            Some(Ok(d)) => d.operation.as_ref(),
            _ => None,
        }
    }

    fn poll(&mut self) {
        if let Some(result) = self.load.poll() {
            if let Ok(loaded) = &result
                && loaded.operation.is_none()
                && let Ok(commits) = &loaded.commits
            {
                let hashes: Vec<String> = commits.iter().map(|c| c.hash.clone()).collect();
                // Keep the plan unless the branch moved.
                if hashes != self.original {
                    if !self.original.is_empty() {
                        self.events.toast("The branch changed; the plan was reset.");
                        self.confirm = None;
                    }
                    self.items = commits.iter().cloned().map(Item::new).collect();
                    self.original = hashes;
                    self.selected = 0;
                }
            }
            self.data = Some(result);
        }
        if let Some(result) = self.action.poll() {
            self.events.push(FeatureEvent::Changed);
            match result {
                Ok(Done::Started(RebaseOutcome::Completed)) => {
                    self.events.toast("Rebase finished");
                    self.events.push(FeatureEvent::Close);
                    return;
                }
                Ok(Done::Started(RebaseOutcome::Conflicts(files))) => {
                    self.note = format!("Conflicts in:\n{}", files.join("\n"));
                }
                Ok(Done::Started(RebaseOutcome::Stopped(message))) => self.note = message,
                Ok(Done::Started(RebaseOutcome::AutostashConflicts(files))) => {
                    self.stash_conflicts = files;
                }
                Ok(Done::Operation(message)) => {
                    self.note = message;
                    if git::operation_in_progress(&self.repo).is_none() {
                        let what = if self.last == Some("abort") {
                            "Rebase aborted"
                        } else {
                            "Rebase finished"
                        };
                        self.events.toast(what);
                        self.events.push(FeatureEvent::Close);
                        return;
                    }
                }
                Err(e) => self.events.error(e),
            }
            self.reload();
        }
    }

    /// Close, asking first if a plan would be lost.
    fn close(&mut self) {
        if self.has_unsaved_work() {
            self.confirm = Some(Confirm {
                title: "Discard the rebase plan?".into(),
                body: "Your changes to the order and actions will be lost.".into(),
                button: "Discard".into(),
                destructive: true,
                action: Action::Close,
            });
        } else {
            self.events.push(FeatureEvent::Close);
        }
    }

    fn start(&mut self, action: Action) {
        if matches!(action, Action::Close) {
            self.events.push(FeatureEvent::Close);
            return;
        }
        if self.action.running() {
            return;
        }
        self.last = Some(match action {
            Action::Start(..) => "start",
            Action::Continue => "continue",
            Action::Skip => "skip",
            Action::Abort => "abort",
            Action::Close => return,
        });
        let (repo, base) = (self.repo.clone(), self.base.clone());
        self.action.start(&self.ctx, move || run(&repo, &base, action));
    }

    fn ask_start(&mut self) {
        let count = |k: Kind| self.items.iter().filter(|i| i.kind == k).count();
        let mut lines = Vec::new();
        for (kind, name, ..) in &KINDS[1..] {
            let n = count(*kind);
            if n > 0 {
                lines.push(format!("{name}: {n} commit(s)"));
            }
        }
        let (rewrites, pushed) = rewritten(&self.items, &self.original);
        lines.push(format!("{rewrites} commit(s) will be rewritten."));
        if pushed > 0 {
            lines.push(format!(
                "{pushed} of them are already pushed: you will have to force push, and others \
                 who pulled them are affected."
            ));
        }
        if count(Kind::Drop) == self.items.len() {
            lines.push("Every commit is dropped.".into());
        }
        self.confirm = Some(Confirm {
            title: "Rewrite history?".into(),
            body: lines.join("\n"),
            button: "Start rebase".into(),
            destructive: pushed > 0 || count(Kind::Drop) > 0,
            action: Action::Start(steps(&self.items), self.autostash),
        });
    }

    fn set_kind(&mut self, index: usize, kind: Kind) {
        let Some(item) = self.items.get_mut(index) else { return };
        item.kind = kind;
        item.custom = false;
        item.message = item.commit.message.clone();
    }

    fn keys(&mut self, ctx: &egui::Context) {
        if self.confirm.is_some() || !common::keys_free(ctx) || self.in_progress().is_some() {
            return;
        }
        let len = self.items.len();
        if len == 0 {
            return;
        }
        let key = |m, k| ctx.input_mut(|i| i.consume_key(m, k));
        // Alt first: the plain pattern would match as well.
        if key(Modifiers::ALT, Key::ArrowUp) && self.selected > 0 {
            self.selected = move_item(&mut self.items, self.selected, self.selected - 1);
            self.scroll_to = true;
        }
        if key(Modifiers::ALT, Key::ArrowDown) && self.selected + 1 < len {
            self.selected = move_item(&mut self.items, self.selected, self.selected + 2);
            self.scroll_to = true;
        }
        if key(Modifiers::NONE, Key::ArrowUp) {
            self.selected = self.selected.saturating_sub(1);
            self.scroll_to = true;
        }
        if key(Modifiers::NONE, Key::ArrowDown) {
            self.selected = (self.selected + 1).min(len - 1);
            self.scroll_to = true;
        }
        for (kind, _, shortcut, _) in KINDS {
            if key(Modifiers::NONE, shortcut) {
                self.set_kind(self.selected, kind);
            }
        }
    }

    /// A stopped rebase: resolve, continue, skip or abort.
    fn stopped(&mut self, ui: &mut egui::Ui) {
        let p = Palette::of(ui);
        let Some(Ok(data)) = &self.data else { return };
        let Some(op) = &data.operation else { return };
        let busy = self.action.running();
        let rebase = op.kind == "rebase";
        let mut action = None;
        let mut conflicts = false;
        ui.vertical_centered(|ui| {
            ui.add_space((ui.available_height() * 0.18).min(100.0));
            let step = op.step.map_or(String::new(), |(a, b)| format!(" at commit {a} of {b}"));
            let title = if rebase {
                format!("Rebase stopped{step}")
            } else {
                format!("A {} is in progress", op.kind)
            };
            ui.label(RichText::new(title).font(semibold(TextSize::XL)));
            ui.add_space(Space::SM);
            let text = if op.unresolved > 0 {
                format!("{} file(s) in conflict:\n{}", op.unresolved, data.conflicted.join("\n"))
            } else if rebase {
                "No conflicts are left. Continue when you are ready.".to_string()
            } else {
                "Finish or abort it before rebasing.".to_string()
            };
            ui.label(RichText::new(text).color(p.text_dim));
            if !self.note.is_empty() && op.unresolved == 0 {
                ui.add_space(Space::XS);
                ui.label(RichText::new(&self.note).color(p.text_dim).size(TextSize::SM));
            }
            ui.add_space(Space::MD);
            if op.unresolved > 0 {
                conflicts = common::primary(ui, true, "Open conflict editor").clicked();
                ui.add_space(Space::XS);
            }
            if rebase {
                if common::primary(ui, !busy && op.unresolved == 0, "Continue rebase").clicked() {
                    action = Some(Action::Continue);
                }
                if common::button(ui, !busy, "Skip this commit").clicked() {
                    action = Some(Action::Skip);
                }
                if common::button(ui, !busy, "Abort rebase").clicked() {
                    action = Some(Action::Abort);
                }
            }
            if busy {
                ui.spinner();
            }
        });
        if conflicts {
            let editor = ConflictEditor::new(self.repo.clone(), None, &self.ctx);
            self.events.push(FeatureEvent::Open(Box::new(editor)));
        }
        match action {
            Some(Action::Continue) => self.start(Action::Continue),
            Some(action) => {
                let (title, body) = match action {
                    Action::Skip => ("Skip this commit?", "Its changes are left out."),
                    _ => (
                        "Abort the rebase?",
                        "The branch goes back to where it was; resolutions are lost.",
                    ),
                };
                self.confirm = Some(Confirm {
                    title: title.into(),
                    body: body.into(),
                    button: "Yes".into(),
                    destructive: true,
                    action,
                });
            }
            None => {}
        }
    }

    fn commit_list(&mut self, ui: &mut egui::Ui) {
        let p = Palette::of(ui);
        let width = ui.available_width();
        let len = self.items.len();
        let mut area = egui::ScrollArea::vertical().auto_shrink([false, false]);
        if self.scroll_to {
            let offset = self.selected as f32 * ROW - ui.available_height() / 2.0;
            area = area.vertical_scroll_offset(offset.max(0.0));
            self.scroll_to = false;
        }
        let mut kind = None;
        let mut moved = None;
        let mut pointer_y = None;
        let mut released = false;
        area.show_viewport(ui, |ui, viewport| {
            ui.set_height(len as f32 * ROW);
            ui.set_width(width);
            let origin = ui.max_rect().min;
            let first = (viewport.min.y / ROW).max(0.0) as usize;
            let last = ((viewport.max.y / ROW).ceil() as usize).min(len);
            // The dragged row must stay interactive even when scrolled away.
            let dragged_outside = self.dragging.filter(|d| !(first..last).contains(d));
            for i in (first..last).chain(dragged_outside) {
                let item = &self.items[i];
                let rect = Rect::from_min_size(
                    pos2(origin.x, origin.y + i as f32 * ROW),
                    vec2(width, ROW),
                );
                let id = ui.scope_id().with(("commit", &item.commit.hash));
                let response = ui.interact(rect, id, Sense::click_and_drag()).pointer();
                if self.selected == i {
                    ui.painter().rect_filled(rect.shrink(1.0), Radius::MD, p.selected);
                } else if response.hovered() {
                    ui.painter().rect_filled(rect.shrink(1.0), Radius::MD, p.hover);
                }
                if response.clicked() || response.drag_started() {
                    self.selected = i;
                }
                if response.drag_started() {
                    self.dragging = Some(i);
                }
                if response.dragged() {
                    pointer_y = response.interact_pointer_pos().map(|q| q.y);
                    ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
                }
                released |= response.drag_stopped();
                // Grip dots.
                for x in [0.0, 5.0] {
                    for y in [-5.0, 0.0, 5.0] {
                        let at = pos2(rect.left() + 10.0 + x, rect.center().y + y);
                        ui.painter().circle_filled(at, 1.3, p.text_dim.gamma_multiply(0.7));
                    }
                }
                let combo = Rect::from_min_size(
                    pos2(rect.left() + 26.0, rect.top() + 4.0),
                    vec2(100.0, ROW - 8.0),
                );
                let mut child = ui.new_child(
                    UiBuilder::new()
                        .id_salt(id)
                        .max_rect(combo)
                        .layout(egui::Layout::left_to_right(egui::Align::Center)),
                );
                let color = match item.kind {
                    Kind::Pick => p.text,
                    Kind::Reword => p.accent,
                    Kind::Squash | Kind::Fixup => p.modified,
                    Kind::Drop => p.deleted,
                };
                let name = KINDS.iter().find(|k| k.0 == item.kind).map_or("", |k| k.1);
                egui::ComboBox::from_id_salt(id.with("kind"))
                    .width(92.0)
                    .selected_text(RichText::new(name).color(color))
                    .show_ui(&mut child, |ui| {
                        for (value, name, _, help) in KINDS {
                            let option = ui.selectable_label(item.kind == value, name);
                            if option.on_hover_text(help).clicked() && item.kind != value {
                                kind = Some((i, value));
                            }
                        }
                    })
                    .response
                    .pointer();
                let y = rect.center().y;
                let melded = matches!(item.kind, Kind::Squash | Kind::Fixup);
                let indent = if melded { 16.0 } else { 0.0 };
                let right = rect.right() - 66.0;
                let author_width = (width * 0.28).min(260.0);
                let subject_left = rect.left() + 138.0 + indent;
                let mut format = (FontId::proportional(TextSize::MD), p.text);
                if item.kind == Kind::Drop {
                    format.1 = p.text_dim;
                }
                let subject = if item.kind == Kind::Reword || item.custom {
                    item.message.lines().next().unwrap_or_default()
                } else {
                    &item.commit.subject
                };
                let badge_space = if item.commit.pushed { 62.0 } else { 0.0 };
                widgets::text_line(
                    ui.painter(),
                    pos2(subject_left, y),
                    right - author_width - badge_space - subject_left - 8.0,
                    &[
                        (common::short(&item.commit.hash), FontId::monospace(TextSize::SM), p.text_dim),
                        ("   ", FontId::proportional(TextSize::MD), p.text_dim),
                        (subject, format.0, format.1),
                    ],
                );
                if item.kind == Kind::Drop {
                    let stroke = egui::Stroke::new(1.0, p.deleted.gamma_multiply(0.7));
                    ui.painter().hline(subject_left..=right - author_width - 8.0, y, stroke);
                }
                if item.commit.pushed {
                    widgets::badge(
                        ui.painter(),
                        right - author_width - 4.0,
                        y,
                        "pushed",
                        p.modified.gamma_multiply(0.22),
                        p.modified,
                    );
                }
                let meta = format!("{}  ·  {}", item.commit.author, item.commit.date);
                widgets::text_line(
                    ui.painter(),
                    pos2(right - author_width, y),
                    author_width,
                    &[(&meta, FontId::proportional(TextSize::SM), p.text_dim)],
                );
                let arrows = Rect::from_min_max(
                    pos2(rect.right() - 62.0, rect.top()),
                    pos2(rect.right() - 6.0, rect.bottom()),
                );
                let mut child = ui.new_child(
                    UiBuilder::new()
                        .id_salt(id.with("move"))
                        .max_rect(arrows)
                        .layout(egui::Layout::left_to_right(egui::Align::Center)),
                );
                child.spacing_mut().item_spacing.x = 2.0;
                let button = child.add_enabled_ui(i > 0, |ui| {
                    crate::ui::widgets::icon_button(ui, crate::ui::widgets::Icon::ArrowUp, "Move up")
                });
                if button.inner.clicked() {
                    moved = Some((i, i - 1));
                }
                let button = child.add_enabled_ui(i + 1 < len, |ui| {
                    crate::ui::widgets::icon_button(ui, crate::ui::widgets::Icon::ArrowDown, "Move down")
                });
                if button.inner.clicked() {
                    moved = Some((i, i + 2));
                }
            }
            if self.dragging.is_some()
                && let Some(y) = pointer_y.or_else(|| ui.input(|i| i.pointer.latest_pos()).map(|q| q.y))
            {
                let before = (((y - origin.y) / ROW).round().max(0.0) as usize).min(len);
                let line = origin.y + before as f32 * ROW;
                let x = egui::Rangef::new(origin.x + 6.0, origin.x + width - 6.0);
                ui.painter().hline(x, line, egui::Stroke::new(2.0, p.accent));
                let clip = ui.clip_rect();
                if y < clip.top() + 12.0 {
                    ui.scroll_with_delta(vec2(0.0, 8.0));
                } else if y > clip.bottom() - 12.0 {
                    ui.scroll_with_delta(vec2(0.0, -8.0));
                }
                if released {
                    moved = self.dragging.map(|from| (from, before));
                }
            }
        });
        if released || !ui.input(|i| i.pointer.any_down()) {
            self.dragging = None;
        }
        if let Some((i, value)) = kind {
            self.selected = i;
            self.set_kind(i, value);
        }
        if let Some((from, before)) = moved {
            self.selected = move_item(&mut self.items, from, before);
        }
    }

    fn message_editor(&mut self, ui: &mut egui::Ui) {
        let p = Palette::of(ui);
        let index = self.selected;
        let Some(kind) = self.items.get(index).map(|i| i.kind) else { return };
        if !matches!(kind, Kind::Reword | Kind::Squash) {
            return;
        }
        let default = if kind == Kind::Squash { combined(&self.items, index) } else { String::new() };
        let frame = egui::Frame::new().fill(p.panel_bg).inner_margin(egui::Margin::symmetric(12, 8));
        let item = &mut self.items[index];
        egui::Panel::bottom("rebase-message")
            .resizable(true)
            .default_size(150.0)
            .size_range(90.0..=360.0)
            .frame(frame)
            .show(ui, |ui| {
                if kind == Kind::Squash {
                    let changed = ui
                        .checkbox(&mut item.custom, "Write the combined message myself").pointer()
                        .changed();
                    if changed && item.custom {
                        item.message = default.clone();
                    }
                } else {
                    ui.label(RichText::new("New commit message").font(semibold(TextSize::SM)));
                }
                egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                    let mut preview = default.clone();
                    let editable = kind == Kind::Reword || item.custom;
                    let text = if editable { &mut item.message } else { &mut preview };
                    ui.add_enabled(
                        editable,
                        egui::TextEdit::multiline(text)
                            .desired_width(f32::INFINITY)
                            .desired_rows(5),
                    );
                });
            });
    }

    fn plan(&mut self, ui: &mut egui::Ui) {
        let p = Palette::of(ui);
        let Some(Ok(data)) = &self.data else { return };
        if let Err(e) = &data.commits {
            return widgets::empty_state(ui, "These commits cannot be rebased", e);
        }
        if self.items.is_empty() {
            return widgets::empty_state(ui, "Nothing to rebase", "There are no commits after the base.");
        }
        let dirty = data.dirty;
        let problem = problem(&self.items);
        let (rewrites, pushed) = rewritten(&self.items, &self.original);
        let busy = self.action.running() || self.load.running();
        if pushed > 0 {
            common::banner(ui, p.modified, |ui| {
                ui.label(format!(
                    "{pushed} pushed commit(s) will be rewritten; a force push will be needed."
                ));
            });
        }
        let mut start = false;
        let mut reset = false;
        egui::Panel::bottom("rebase-actions")
            .frame(egui::Frame::new().fill(p.panel_bg).inner_margin(egui::Margin::symmetric(12, 8)))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.checkbox(&mut self.autostash, "Auto-stash uncommitted changes").pointer();
                    if dirty > 0 {
                        let color = if self.autostash { p.text_dim } else { p.deleted };
                        ui.label(RichText::new(format!("({dirty} changed)")).color(color));
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let ready = !busy
                            && problem.is_none()
                            && rewrites > 0
                            && (self.autostash || dirty == 0);
                        start = common::primary(ui, ready, "Start rebase").clicked();
                        reset = common::button(ui, rewrites > 0, "Reset plan").clicked();
                        if busy {
                            ui.spinner();
                        }
                        if let Some(problem) = problem {
                            ui.label(RichText::new(problem).color(p.deleted));
                        }
                    });
                });
            });
        self.message_editor(ui);
        egui::CentralPanel::no_frame().show(ui, |ui| {
            ui.add_space(2.0);
            ui.label(
                RichText::new(crate::platform::keys(
                    "   Applied from top (oldest) to bottom. Drag to reorder, Alt+↑/↓ to move, \
                     P R S F D to choose the action.",
                ))
                .color(p.text_dim)
                .size(TextSize::SM),
            );
            ui.add_space(2.0);
            self.commit_list(ui);
        });
        if reset {
            self.original.clear();
            self.reload();
        }
        if start {
            self.ask_start();
        }
    }
}

impl Feature for RebaseEditor {
    fn show(&mut self, ui: &mut egui::Ui) -> FeatureEvent {
        let ctx = ui.ctx().clone();
        self.poll();
        let asking = self.confirm.is_some();
        self.keys(&ctx);
        let p = Palette::of(ui);
        ui.painter().rect_filled(ui.available_rect_before_wrap(), 0.0, p.bg);
        let base = if self.base.is_empty() { "the root" } else { common::short(&self.base) };
        let context = format!("{} commit(s) onto {base}", self.items.len());
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            if common::header(ui, "Interactive rebase", &context, true, |_| {}) {
                self.close();
            }
            ui.spacing_mut().item_spacing.y = 5.0;
            if !self.stash_conflicts.is_empty() {
                let mut open = false;
                common::banner(ui, p.deleted, |ui| {
                    ui.label(format!(
                        "Rebase finished, but re-applying your uncommitted changes conflicted in \
                         {}. They are also still in the stash.",
                        self.stash_conflicts.join(", ")
                    ));
                    open = ui.button("Open conflict editor").clicked();
                });
                if open {
                    let editor = ConflictEditor::new(self.repo.clone(), None, &self.ctx);
                    self.events.push(FeatureEvent::Open(Box::new(editor)));
                }
                return;
            }
            match &self.data {
                None => common::loading(ui),
                Some(Err(e)) => widgets::empty_state(ui, "Could not read the repository", e),
                Some(Ok(d)) if d.operation.is_some() => self.stopped(ui),
                Some(Ok(_)) => self.plan(ui),
            }
        });
        if let Some(action) = common::confirm(&ctx, &mut self.confirm) {
            self.start(action);
        }
        if !asking && self.confirm.is_none() && common::escape(&ctx) {
            self.close();
        }
        self.events.next(&ctx)
    }

    fn has_unsaved_work(&self) -> bool {
        // Once the plan runs or git has stopped, it is git that holds it.
        !self.action.running()
            && self.in_progress().is_none()
            && self
                .items
                .iter()
                .zip(&self.original)
                .any(|(item, hash)| item.commit.hash != *hash || item.kind != Kind::Pick)
    }

    fn refresh(&mut self) {
        if !self.action.running() {
            self.reload();
        }
    }
}

#[cfg(test)]
impl RebaseEditor {
    pub(super) fn idle(&self) -> bool {
        !self.load.running() && !self.action.running()
    }

    pub(super) fn item_count(&self) -> usize {
        self.items.len()
    }

    pub(super) fn choose(&mut self, index: usize, kind: Kind) {
        self.set_kind(index, kind);
        self.selected = index;
    }

    pub(super) fn start_confirmed(&mut self) {
        self.ask_start();
        if let Some(c) = self.confirm.take() {
            self.start(c.action);
        }
    }

    pub(super) fn stopped_on_conflicts(&self) -> bool {
        self.in_progress().is_some_and(|o| o.unresolved > 0)
    }
}
