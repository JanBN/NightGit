//! Where HEAD or a branch has been, and ways to get back there.
use crate::ui::widgets::Pointer as _;
use crate::theme::{Radius, Space, TextSize};
use super::common::{self, Confirm, Events, Task};
use super::{Feature, FeatureEvent};
use crate::git::{self, GitResult, ReflogEntry};
use crate::model::{ChangeKind, ResetMode};
use crate::theme::Palette;
use crate::ui::fonts::semibold;
use crate::ui::widgets;
use egui::{FontId, RichText, Sense, pos2, vec2};
use std::path::{Path, PathBuf};

const ROW: f32 = 30.0;
const COUNT: usize = 2_000;

struct Loaded {
    entries: Vec<ReflogEntry>,
    branches: Vec<String>,
    /// Current branch, or "detached HEAD".
    current: String,
    head: String,
    /// Tracked files with uncommitted changes.
    dirty: usize,
}

fn load(repo: &Path, reference: &str) -> GitResult<Loaded> {
    let status = git::status(repo)?;
    let tracked = status.unstaged.iter().filter(|c| c.kind != ChangeKind::Untracked);
    let dirty = tracked.chain(&status.staged).count();
    Ok(Loaded {
        entries: git::reflog(repo, reference, COUNT)?,
        branches: git::branches(repo)?
            .into_iter()
            .filter(|b| !b.is_remote)
            .map(|b| b.name)
            .collect(),
        current: if status.detached { "detached HEAD".into() } else { status.branch },
        head: status.head,
        dirty,
    })
}

/// Case-insensitive search over everything shown in a row.
pub(super) fn matches(entry: &ReflogEntry, needle: &str) -> bool {
    needle.is_empty()
        || [&entry.action, &entry.message, &entry.subject, &entry.hash, &entry.date]
            .iter()
            .any(|field| field.to_lowercase().contains(needle))
}

#[derive(Clone)]
enum Action {
    Branch { name: String, hash: String },
    Keep(String),
    Hard(String),
}

fn run(repo: &Path, action: Action) -> GitResult<String> {
    match action {
        Action::Branch { name, hash } => {
            git::create_branch_only(repo, &name, &hash)?;
            Ok(format!("Created branch {name}"))
        }
        Action::Keep(hash) => {
            git::reset_keep(repo, &hash)?;
            Ok(format!("Restored to {}", common::short(&hash)))
        }
        Action::Hard(hash) => {
            git::reset(repo, &hash, ResetMode::Hard)?;
            Ok(format!("Reset to {}", common::short(&hash)))
        }
    }
}

pub struct ReflogView {
    repo: PathBuf,
    ctx: egui::Context,
    reference: String,
    load: Task<Loaded>,
    data: Option<Result<Loaded, String>>,
    filter: String,
    /// Index into the entries.
    selected: Option<usize>,
    /// Name being typed for a new branch at this hash.
    new_branch: Option<(String, String)>,
    action: Task<String>,
    confirm: Option<Confirm<Action>>,
    events: Events,
}

impl ReflogView {
    pub fn new(repo: PathBuf, ctx: &egui::Context) -> Self {
        let mut view = Self {
            repo,
            ctx: ctx.clone(),
            reference: "HEAD".into(),
            load: Task::default(),
            data: None,
            filter: String::new(),
            selected: None,
            new_branch: None,
            action: Task::default(),
            confirm: None,
            events: Events::default(),
        };
        view.reload();
        view
    }

    fn reload(&mut self) {
        let (repo, reference) = (self.repo.clone(), self.reference.clone());
        self.load.start(&self.ctx, move || load(&repo, &reference));
    }

    fn poll(&mut self) {
        if let Some(result) = self.load.poll() {
            // Indices shift when new entries appear: follow the selected commit.
            let hash = self.selected_entry().map(|e| (e.hash.clone(), e.date.clone()));
            self.data = Some(result);
            self.selected = match (&self.data, hash) {
                (Some(Ok(d)), Some((hash, date))) => {
                    d.entries.iter().position(|e| e.hash == hash && e.date == date)
                }
                _ => None,
            };
        }
        if let Some(result) = self.action.poll() {
            match result {
                Ok(message) => self.events.toast(message),
                Err(e) => self.events.error(e),
            }
            self.events.push(FeatureEvent::Changed);
            self.reload();
        }
    }

    fn selected_entry(&self) -> Option<&ReflogEntry> {
        match &self.data {
            Some(Ok(d)) => d.entries.get(self.selected?),
            _ => None,
        }
    }

    fn start(&mut self, action: Action) {
        if !self.action.running() {
            let repo = self.repo.clone();
            self.action.start(&self.ctx, move || run(&repo, action));
        }
    }

    fn footer(&mut self, ui: &mut egui::Ui) {
        let p = Palette::of(ui);
        let Some(Ok(data)) = &self.data else { return };
        let Some(entry) = self.selected_entry().cloned() else { return };
        let (current, dirty) = (data.current.clone(), data.dirty);
        let busy = self.action.running() || self.load.running();
        let mut branch = false;
        let mut keep = false;
        let mut hard = false;
        let mut copy = false;
        egui::Panel::bottom("reflog-actions")
            .frame(egui::Frame::new().fill(p.panel_bg).inner_margin(egui::Margin::symmetric(12, 8)))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        hard = common::button(ui, !busy, "Hard reset…")
                            .on_hover_text("Discards uncommitted changes")
                            .clicked();
                        keep = common::button(ui, !busy, "Restore (keep changes)")
                            .on_hover_text("Move the branch here, keeping uncommitted changes")
                            .clicked();
                        copy = ui.button("Copy hash").clicked();
                        branch = common::primary(ui, !busy, "Create branch here").clicked();
                        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                            widgets::elided_label(
                                ui,
                                &[
                                    (common::short(&entry.hash), FontId::monospace(TextSize::SM), p.accent),
                                    ("   ", semibold(TextSize::MD), p.text),
                                    (&entry.subject, semibold(TextSize::MD), p.text),
                                ],
                            );
                        });
                    });
                });
            });
        if copy {
            ui.ctx().copy_text(entry.hash.clone());
            self.events.toast("Commit hash copied");
        }
        if branch {
            self.new_branch = Some((String::new(), entry.hash.clone()));
        }
        let target = format!("{} \"{}\"", common::short(&entry.hash), entry.subject);
        if keep {
            self.confirm = Some(Confirm {
                title: "Restore to this point?".into(),
                body: format!(
                    "Moves {current} to {target}.\nUncommitted changes are kept; if they are in \
                     the way nothing happens."
                ),
                button: "Restore".into(),
                destructive: false,
                action: Action::Keep(entry.hash.clone()),
            });
        }
        if hard {
            let lost = if dirty > 0 {
                format!("{dirty} file(s) with uncommitted changes will be PERMANENTLY lost.")
            } else {
                "There are no uncommitted changes to lose.".to_string()
            };
            self.confirm = Some(Confirm {
                title: "Hard reset?".into(),
                body: format!("Moves {current} to {target}.\n{lost}"),
                button: "Hard reset".into(),
                destructive: true,
                action: Action::Hard(entry.hash),
            });
        }
    }

    fn list(&mut self, ui: &mut egui::Ui) {
        let p = Palette::of(ui);
        let data = match &self.data {
            None => return common::loading(ui),
            Some(Err(e)) => return widgets::empty_state(ui, "Could not read the reflog", e),
            Some(Ok(d)) => d,
        };
        let needle = self.filter.to_lowercase();
        let shown: Vec<usize> = (0..data.entries.len())
            .filter(|&i| matches(&data.entries[i], &needle))
            .collect();
        if shown.is_empty() {
            return widgets::empty_state(ui, "No entries", "Nothing in the reflog matches.");
        }
        let mut pick = None;
        egui::ScrollArea::vertical().auto_shrink([false, false]).show_rows(
            ui,
            ROW,
            shown.len(),
            |ui, range| {
                for &i in &shown[range] {
                    let entry = &data.entries[i];
                    let (rect, response) =
                        ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::click());
                    let response = response.pointer();
                    if self.selected == Some(i) {
                        ui.painter().rect_filled(rect, Radius::MD, p.selected);
                    } else if response.hovered() {
                        ui.painter().rect_filled(rect, Radius::MD, p.hover);
                    }
                    let y = rect.center().y;
                    let left = rect.left();
                    if i == 0 && entry.hash == data.head {
                        ui.painter().circle_filled(pos2(left + 7.0, y), 3.5, p.accent);
                    }
                    ui.painter().text(
                        pos2(left + 18.0, y),
                        egui::Align2::LEFT_CENTER,
                        &entry.selector,
                        FontId::monospace(TextSize::SM),
                        p.text_dim,
                    );
                    let action = entry.action.split_whitespace().next().unwrap_or_default();
                    let color = match action {
                        "commit" => p.added,
                        "reset" => p.deleted,
                        "rebase" | "merge" | "cherry-pick" | "revert" => p.conflict,
                        "checkout" => p.accent,
                        _ => p.modified,
                    };
                    let start = left + 150.0;
                    let galley = ui.painter().layout_no_wrap(
                        entry.action.clone(),
                        semibold(TextSize::XS),
                        color,
                    );
                    let pill = egui::Rect::from_min_size(
                        pos2(start, y - 9.0),
                        vec2(galley.size().x + 14.0, 18.0),
                    );
                    ui.painter().rect_filled(pill, 9.0, color.gamma_multiply(0.16));
                    ui.painter().galley(pill.center() - galley.size() / 2.0, galley, color);
                    let text_left = (start + 130.0).max(pill.right() + 10.0);
                    let message =
                        if entry.message.is_empty() { &entry.subject } else { &entry.message };
                    widgets::text_line(
                        ui.painter(),
                        pos2(text_left, y),
                        rect.right() - 220.0 - text_left,
                        &[(message, FontId::proportional(TextSize::MD), p.text)],
                    );
                    ui.painter().text(
                        pos2(rect.right() - 150.0, y),
                        egui::Align2::RIGHT_CENTER,
                        common::short(&entry.hash),
                        FontId::monospace(TextSize::SM),
                        p.accent,
                    );
                    ui.painter().text(
                        pos2(rect.right() - 12.0, y),
                        egui::Align2::RIGHT_CENTER,
                        &entry.date,
                        FontId::proportional(TextSize::SM),
                        p.text_dim,
                    );
                    let hover = format!("{}\n{}", entry.message, entry.subject);
                    if response.on_hover_text(hover).clicked() {
                        pick = Some(i);
                    }
                }
            },
        );
        if pick.is_some() {
            self.selected = pick;
        }
    }

    fn branch_dialog(&mut self, ctx: &egui::Context) {
        let Some((name, hash)) = &mut self.new_branch else { return };
        let mut create = false;
        let mut cancel = false;
        let modal = egui::Modal::new(egui::Id::unique("reflog-branch"))
            .frame(crate::theme::modal_frame(ctx))
            .show(ctx, |ui| {
            let p = Palette::of(ui);
            ui.set_width(380.0);
            ui.label(RichText::new("Create branch").font(semibold(TextSize::LG)));
            ui.colored_label(p.text_dim, format!("Starting at {}", common::short(hash)));
            ui.add_space(Space::SM);
            let field = ui.add(
                egui::TextEdit::singleline(name)
                    .hint_text("Branch name")
                    .desired_width(f32::INFINITY),
            );
            let valid = !name.is_empty()
                && !name.starts_with('-')
                && !name.contains(char::is_whitespace);
            if valid && field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                create = true;
            } else if !field.has_focus() && ui.memory(|m| m.focused().is_none()) {
                field.request_focus();
            }
            ui.add_space(Space::LG);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                ui.spacing_mut().button_padding = egui::vec2(14.0, 6.0);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    create |= common::primary(ui, valid, "Create").clicked();
                    cancel = ui
                        .add(egui::Button::new("Cancel").min_size(egui::vec2(84.0, 32.0)))
                        .clicked();
                });
            });
        });
        if create {
            if let Some((name, hash)) = self.new_branch.take() {
                self.start(Action::Branch { name, hash });
            }
        } else if cancel || modal.should_close() {
            self.new_branch = None;
        }
    }
}

impl Feature for ReflogView {
    fn show(&mut self, ui: &mut egui::Ui) -> FeatureEvent {
        let ctx = ui.ctx().clone();
        self.poll();
        let modal = self.confirm.is_some() || self.new_branch.is_some();
        let p = Palette::of(ui);
        ui.painter().rect_filled(ui.available_rect_before_wrap(), 0.0, p.bg);
        let (branches, count) = match &self.data {
            Some(Ok(d)) => (d.branches.clone(), d.entries.len()),
            _ => (Vec::new(), 0),
        };
        let context = format!("{count} entries");
        let before = self.reference.clone();
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let close = common::header(ui, "Reflog", &context, true, |ui| {
                let filter_resp = ui.add(
                    egui::TextEdit::singleline(&mut self.filter)
                        .hint_text("Filter")
                        .desired_width(200.0),
                );
                crate::ui::widgets::active_filter_border(ui, &filter_resp, !self.filter.trim().is_empty());
                let mut ref_items = Vec::with_capacity(branches.len() + 1);
                ref_items.push(crate::ui::widgets::PickerItem {
                    value: Some("HEAD"),
                    label: "HEAD".into(),
                });
                for name in &branches {
                    ref_items.push(crate::ui::widgets::PickerItem {
                        value: Some(name.as_str()),
                        label: name.as_str().into(),
                    });
                }
                crate::ui::widgets::searchable_ref_picker(
                    ui,
                    "reflog-reference",
                    160.0,
                    &mut self.reference,
                    "HEAD",
                    "Type to filter branches…",
                    &ref_items,
                );
                if self.load.running() || self.action.running() {
                    ui.spinner();
                }
            });
            if close {
                self.events.push(FeatureEvent::Close);
            }
            self.footer(ui);
            self.list(ui);
        });
        if self.reference != before {
            self.selected = None;
            self.data = None;
            self.reload();
        }
        self.branch_dialog(&ctx);
        if let Some(action) = common::confirm(&ctx, &mut self.confirm) {
            self.start(action);
        }
        if !modal && common::escape(&ctx) {
            self.events.push(FeatureEvent::Close);
        }
        self.events.next(&ctx)
    }

    fn refresh(&mut self) {
        if !self.action.running() {
            self.reload();
        }
    }
}

#[cfg(test)]
impl ReflogView {
    pub(super) fn idle(&self) -> bool {
        !self.load.running() && !self.action.running()
    }

    pub(super) fn entry_count(&self) -> usize {
        match &self.data {
            Some(Ok(d)) => d.entries.len(),
            _ => 0,
        }
    }

    pub(super) fn select(&mut self, index: usize) {
        self.selected = Some(index);
    }

    pub(super) fn restore_keep(&mut self, index: usize) {
        if let Some(Ok(d)) = &self.data {
            let hash = d.entries[index].hash.clone();
            self.start(Action::Keep(hash));
        }
    }
}
