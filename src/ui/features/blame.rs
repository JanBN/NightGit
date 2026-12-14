//! Who last changed each line, with a way back through older versions.
use crate::ui::widgets::Pointer as _;
use crate::theme::TextSize;
use super::common::{self, Events, Task};
use super::highlight::{self, Spans};
use super::{DiffTool, Feature, FeatureEvent, HistoryView, code};
use crate::git::{self, BlameLine, DiffSource, GitResult};
use crate::model::{ChangeKind, FileChange};
use crate::theme::Palette;
use crate::ui::fonts::semibold;
use crate::ui::widgets;
use egui::{FontId, RichText, Sense, pos2, vec2};
use std::collections::HashMap;
use std::ops::Range;
use std::path::{Path, PathBuf};

const INFO: f32 = 300.0;

#[derive(Clone, Debug, PartialEq, Eq)]
struct Target {
    path: String,
    /// None = the work tree.
    rev: Option<String>,
}

pub(super) fn uncommitted(hash: &str) -> bool {
    hash.bytes().all(|b| b == b'0')
}

/// First line of the block each line belongs to.
pub(super) fn block_starts(hashes: &[&str]) -> Vec<usize> {
    let mut start = 0;
    (0..hashes.len())
        .map(|i| {
            if i > 0 && hashes[i] != hashes[i - 1] {
                start = i;
            }
            start
        })
        .collect()
}

struct Loaded {
    lines: Vec<BlameLine>,
    starts: Vec<usize>,
    /// Oldest and newest commit time, for the age bar.
    ages: (i64, i64),
    columns: usize,
}

fn load(repo: &Path, target: &Target) -> GitResult<Loaded> {
    let lines = git::blame(repo, &target.path, target.rev.as_deref())?;
    let hashes: Vec<&str> = lines.iter().map(|l| l.hash.as_str()).collect();
    let starts = block_starts(&hashes);
    let times = lines.iter().filter(|l| !uncommitted(&l.hash)).map(|l| l.timestamp);
    let ages = (times.clone().min().unwrap_or(0), times.max().unwrap_or(0));
    let columns = lines.iter().map(|l| code::columns(&l.text)).max().unwrap_or(0);
    Ok(Loaded { lines, starts, ages, columns })
}

/// What to do with a commit once its file change is known.
#[derive(Clone, Copy)]
enum Follow {
    Diff,
    Previous,
}

/// The change the commit made to this file (the file may have had another name).
fn change_in(repo: &Path, path: &str, hash: &str) -> GitResult<FileChange> {
    let files = git::commit_files(repo, hash)?;
    if let Some(change) = files.iter().find(|c| c.path == path) {
        return Ok(change.clone());
    }
    let revision = git::file_history(repo, path, 5_000)?
        .into_iter()
        .find(|r| r.commit.hash == hash);
    Ok(revision.map(|r| r.change).unwrap_or_else(|| FileChange {
        path: path.to_string(),
        old_path: None,
        kind: ChangeKind::Modified,
    }))
}

type Colors = ((bool, u64), Option<Vec<Spans>>);

/// Show a line of the file (1-based) and mark text in it, e.g. search hits.
pub struct Goto {
    pub line: usize,
    /// Per line number: byte ranges to mark.
    pub marks: HashMap<usize, Vec<Range<usize>>>,
}

pub struct BlameView {
    repo: PathBuf,
    ctx: egui::Context,
    target: Target,
    back: Vec<Target>,
    load: Task<Loaded>,
    data: Option<Result<Loaded, String>>,
    colors: Option<Colors>,
    coloring: Task<Colors>,
    follow: Task<(Follow, String, FileChange)>,
    selected: Option<usize>,
    offset_x: f32,
    events: Events,
    embedded: bool,
    show_blame: bool,
    history_request: Option<Option<String>>,
    marks: HashMap<usize, Vec<Range<usize>>>,
    /// Scroll here (0-based) as soon as the lines are loaded.
    scroll_to: Option<usize>,
    focus_line: Option<usize>,
    /// Selected lines (anchor, end), 0-based; for copying and linking to the remote.
    lines_sel: Option<(usize, usize)>,
    dragging: bool,
}

/// What the context menu of a line asked for.
enum MenuAction {
    Copy,
    CopyPath,
    Remote,
    Reveal,
}

impl BlameView {
    pub fn new(repo: PathBuf, path: String, rev: Option<String>, ctx: &egui::Context) -> Self {
        let mut view = Self {
            repo,
            ctx: ctx.clone(),
            target: Target { path, rev },
            back: Vec::new(),
            load: Task::default(),
            data: None,
            colors: None,
            coloring: Task::default(),
            follow: Task::default(),
            selected: None,
            marks: HashMap::new(),
            scroll_to: None,
            focus_line: None,
            lines_sel: None,
            dragging: false,
            offset_x: 0.0,
            events: Events::default(),
            embedded: false,
            show_blame: true,
            history_request: None,
        };
        view.reload();
        view
    }

    pub fn embedded(mut self) -> Self {
        self.embedded = true;
        self
    }

    pub fn show_match(&mut self, goto: Goto) {
        let index = goto.line.saturating_sub(1);
        self.marks = goto.marks;
        self.scroll_to = Some(index);
        self.focus_line = Some(index);
    }

    pub fn set_show_blame(&mut self, show: bool) {
        self.show_blame = show;
    }

    pub fn can_go_back(&self) -> bool {
        !self.back.is_empty()
    }

    pub fn go_back(&mut self) {
        if let Some(target) = self.back.pop() {
            self.go(target);
        }
    }

    pub fn rev(&self) -> Option<&str> {
        self.target.rev.as_deref()
    }

    pub fn is_busy(&self) -> bool {
        self.load.running() || self.follow.running()
    }

    pub fn take_history_request(&mut self) -> Option<Option<String>> {
        self.history_request.take()
    }

    pub fn set_rev(&mut self, rev: Option<String>) {
        if self.target.rev == rev {
            return;
        }
        self.back.push(self.target.clone());
        let path = self.target.path.clone();
        self.go(Target { path, rev });
    }

    fn reload(&mut self) {
        let (repo, target) = (self.repo.clone(), self.target.clone());
        self.load.start(&self.ctx, move || load(&repo, &target));
    }

    fn go(&mut self, target: Target) {
        self.target = target;
        self.data = None;
        self.colors = None;
        self.coloring.cancel();
        self.selected = None;
        self.lines_sel = None;
        self.reload();
    }

    fn sel_range(&self) -> Option<(usize, usize)> {
        self.lines_sel.map(|(a, b)| (a.min(b), a.max(b)))
    }

    fn run_menu(&mut self, ctx: &egui::Context, action: MenuAction) {
        let Some(Ok(data)) = &self.data else { return };
        let range = self.sel_range();
        match action {
            MenuAction::Copy => {
                if let Some((a, b)) = range {
                    let text: Vec<&str> = data.lines[a..=b.min(data.lines.len() - 1)]
                        .iter()
                        .map(|l| l.text.trim_end_matches('\r'))
                        .collect();
                    ctx.copy_text(text.join("\n"));
                }
            }
            MenuAction::CopyPath => ctx.copy_text(self.target.path.clone()),
            MenuAction::Remote => {
                let lines = range.and_then(|(a, b)| {
                    Some((data.lines.get(a)?.line as usize, data.lines.get(b)?.line as usize))
                });
                let rev = self.target.rev.as_deref();
                match super::remote_file_url(&self.repo, &self.target.path, rev, lines, ctx) {
                    Some(url) => {
                        if let Err(e) = crate::azure::open_in_browser(&url) {
                            self.events.error(e);
                        }
                    }
                    None => self.events.error("No supported remote configured for this repository"),
                }
            }
            MenuAction::Reveal => {
                if let Err(e) = crate::launcher::reveal_in_explorer(&self.repo.join(&self.target.path)) {
                    self.events.error(e);
                }
            }
        }
    }

    fn colorize(&mut self, key: (bool, u64)) {
        let Some(Ok(data)) = &self.data else { return };
        if self.coloring.running() || self.colors.as_ref().is_some_and(|c| c.0 == key) {
            return;
        }
        let path = self.target.path.clone();
        let lines: Vec<String> = data.lines.iter().map(|l| l.text.clone()).collect();
        let dark = key.0;
        self.coloring
            .start(&self.ctx, move || Ok((key, highlight::highlight(&path, &lines, dark))));
    }

    fn poll(&mut self) {
        if let Some(result) = self.load.poll() {
            if let Ok(data) = &result
                && self.selected.is_some_and(|i| i >= data.lines.len())
            {
                self.selected = None;
            }
            self.data = Some(result);
            self.colors = None;
            self.coloring.cancel();
        }
        if let Some(Ok(colors)) = self.coloring.poll() {
            self.colors = Some(colors);
        }
        if let Some(result) = self.follow.poll() {
            match result {
                Ok((Follow::Diff, hash, change)) => {
                    let view = if uncommitted(&hash) {
                        DiffTool::working(self.repo.clone(), change, false, &self.ctx)
                    } else {
                        let source = DiffSource::Commit(hash);
                        DiffTool::readonly(self.repo.clone(), change, source, &self.ctx)
                    };
                    self.events.push(FeatureEvent::Open(Box::new(view)));
                }
                Ok((Follow::Previous, hash, change)) => {
                    if change.kind == ChangeKind::Added {
                        self.events.toast("The file was created in that commit.");
                    } else {
                        self.back.push(self.target.clone());
                        self.go(Target {
                            path: change.old_path.unwrap_or(change.path),
                            rev: Some(format!("{hash}^")),
                        });
                    }
                }
                Err(e) => self.events.error(e),
            }
        }
    }

    fn follow(&mut self, what: Follow, hash: String) {
        let (repo, path) = (self.repo.clone(), self.target.path.clone());
        self.follow.start(&self.ctx, move || {
            let change = if uncommitted(&hash) {
                let status = git::status(&repo)?;
                let found = status.unstaged.into_iter().find(|c| c.path == path);
                found.unwrap_or(FileChange { path, old_path: None, kind: ChangeKind::Modified })
            } else {
                change_in(&repo, &path, &hash)?
            };
            Ok((what, hash, change))
        });
    }

    /// Details and actions for the selected commit.
    fn footer(&mut self, ui: &mut egui::Ui) {
        let p = Palette::of(ui);
        let Some(Ok(data)) = &self.data else { return };
        let Some(line) = self.selected.and_then(|i| data.lines.get(i)).cloned() else { return };
        let new = uncommitted(&line.hash);
        let busy = self.follow.running();
        let mut follow = None;
        let mut history = false;
        let mut copy = false;
        egui::Panel::bottom("blame-commit")
            .frame(egui::Frame::new().fill(p.panel_bg).inner_margin(egui::Margin::symmetric(12, 8)))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if !new {
                            copy = ui.button("Copy hash").clicked();
                            if common::button(ui, !busy, "Blame previous")
                                .on_hover_text("Show the file as it was before this commit")
                                .clicked()
                            {
                                follow = Some(Follow::Previous);
                            }
                        }
                        history = ui.button("File history").clicked();
                        if common::primary(ui, !busy, "View changes").clicked() {
                            follow = Some(Follow::Diff);
                        }
                        ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                            let subject =
                                if new { "Not committed yet" } else { line.subject.as_str() };
                            widgets::elided_label(ui, &[(subject, semibold(TextSize::MD), p.text)]);
                            if !new {
                                let meta = format!(
                                    "{}  ·  {}  ·  {}",
                                    common::short(&line.hash),
                                    line.author,
                                    line.date
                                );
                                let font = FontId::proportional(TextSize::SM);
                                widgets::elided_label(ui, &[(&meta, font, p.text_dim)]);
                            }
                        });
                    });
                });
            });
        if copy {
            ui.ctx().copy_text(line.hash.clone());
            self.events.toast("Commit hash copied");
        }
        if history {
            if self.embedded {
                self.history_request = Some((!new).then(|| line.hash.clone()));
            } else {
                let mut view =
                    HistoryView::new(self.repo.clone(), self.target.path.clone(), &self.ctx);
                if !new {
                    view = view.at(line.hash.clone());
                }
                self.events.push(FeatureEvent::Open(Box::new(view)));
            }
        }
        if let Some(what) = follow {
            self.follow(what, line.hash);
        }
    }

    fn body(&mut self, ui: &mut egui::Ui) {
        let p = Palette::of(ui);
        let data = match &self.data {
            None => return common::loading(ui),
            Some(Err(e)) => return widgets::empty_state(ui, "Could not blame this file", e),
            Some(Ok(d)) if d.lines.is_empty() => {
                return widgets::empty_state(ui, "Empty file", "There are no lines to blame.");
            }
            Some(Ok(d)) => d,
        };
        let cw = code::char_width(ui);
        let width = ui.available_width();
        let info_w = if self.show_blame { INFO } else { 0.0 };
        let gutter = info_w + cw * 6.0 + 16.0;
        let visible = width - gutter;
        let max_x = data.columns as f32 * cw + 40.0 - visible;
        code::scroll_x(ui, ui.available_rect_before_wrap(), &mut self.offset_x, max_x);
        let height = ui.available_height() - if max_x > 0.0 { 10.0 } else { 0.0 };

        let selected_hash = self.selected.and_then(|i| data.lines.get(i)).map(|l| l.hash.as_str());
        let spans = self.colors.as_ref().and_then(|c| c.1.as_ref());
        let offset = self.offset_x;
        let mut pick = None;
        let mut open = None;
        let mut menu = None;
        let mut sel = self.lines_sel;
        let mut dragging = self.dragging;
        let picked = self.sel_range();
        let (down, shift) = ui.input(|i| (i.pointer.primary_down(), i.modifiers.shift));
        if !down {
            dragging = false;
        }
        let mut area = egui::ScrollArea::vertical()
            .id_salt(("blame", &self.target.path, &self.target.rev))
            .max_height(height)
            .auto_shrink([false, false]);
        if let Some(line) = self.scroll_to.take() {
            let row = code::ROW + ui.spacing().item_spacing.y;
            area = area.vertical_scroll_offset((line as f32 * row - height * 0.35).max(0.0));
        }
        area
            .show_rows(ui, code::ROW, data.lines.len(), |ui, range| {
                for i in range {
                    let line = &data.lines[i];
                    let (rect, response) =
                        ui.allocate_exact_size(vec2(width, code::ROW), Sense::click_and_drag());
                    let response = response.pointer();
                    let first = data.starts[i];
                    let new = uncommitted(&line.hash);
                    if self.show_blame {
                        let info = egui::Rect::from_min_size(rect.min, vec2(INFO, rect.height()));
                        ui.painter().rect_filled(info, 0.0, p.panel_bg);
                    }
                    if picked.is_some_and(|(a, b)| (a..=b).contains(&i)) {
                        ui.painter().rect_filled(rect, 0.0, p.accent.gamma_multiply(0.28));
                    } else if self.focus_line == Some(i) {
                        ui.painter().rect_filled(rect, 0.0, p.modified.gamma_multiply(0.16));
                    } else if selected_hash == Some(line.hash.as_str()) {
                        ui.painter().rect_filled(rect, 0.0, p.accent.gamma_multiply(0.14));
                    } else if response.hovered() {
                        ui.painter().rect_filled(rect, 0.0, p.hover.gamma_multiply(0.6));
                    }
                    let y = rect.center().y;
                    if self.show_blame {
                        // Newer commits are more intense.
                        let (oldest, newest) = data.ages;
                        let age = if newest > oldest {
                            (line.timestamp - oldest) as f32 / (newest - oldest) as f32
                        } else {
                            1.0
                        };
                        let color =
                            if new { p.modified } else { p.accent.gamma_multiply(0.2 + 0.8 * age) };
                        let bar = egui::Rect::from_min_size(rect.min, vec2(3.0, rect.height()));
                        ui.painter().rect_filled(bar, 0.0, color);
                        if i == first {
                            if i > 0 {
                                let stroke = egui::Stroke::new(1.0, p.border);
                                ui.painter().hline(rect.x_range(), rect.top(), stroke);
                            }
                            let who = if new { "Uncommitted" } else { line.author.as_str() };
                            widgets::text_line(
                                ui.painter(),
                                pos2(rect.left() + 10.0, y),
                                INFO - 110.0,
                                &[
                                    (who, semibold(TextSize::SM), p.text),
                                    ("  ", FontId::proportional(TextSize::SM), p.text_dim),
                                    // git invents a summary for uncommitted lines.
                                    (
                                        if new { "" } else { &line.subject },
                                        FontId::proportional(TextSize::SM),
                                        p.text_dim,
                                    ),
                                ],
                            );
                            // Date without the time.
                            let day = line.date.rsplit_once(' ').map_or("", |(d, _)| d);
                            ui.painter().text(
                                pos2(rect.left() + INFO - 8.0, y),
                                egui::Align2::RIGHT_CENTER,
                                day,
                                FontId::proportional(TextSize::XS),
                                p.text_dim,
                            );
                        }
                    }
                    code::number(ui, pos2(rect.left() + gutter - 12.0, y), line.line);
                    let mut text = rect;
                    text.min.x += gutter;
                    let colors = spans.and_then(|s| s.get(i));
                    let marks = self.marks.get(&(line.line as usize)).map_or(&[][..], Vec::as_slice);
                    let job = code::line_job(
                        &line.text,
                        colors,
                        marks,
                        p.modified.gamma_multiply(0.45),
                        p.text,
                    );
                    code::paint(ui, text, offset, job);
                    let response = if new {
                        response
                    } else {
                        response.on_hover_ui_at_pointer(|ui| {
                            ui.label(RichText::new(&line.subject).font(semibold(TextSize::SM)));
                            ui.label(format!(
                                "{}  ·  {}  ·  {}",
                                common::short(&line.hash),
                                line.author,
                                line.date
                            ));
                        })
                    };
                    if response.drag_started_by(egui::PointerButton::Primary) {
                        dragging = true;
                        sel = Some((i, i));
                    } else if dragging && down && ui.rect_contains_pointer(rect) {
                        if let Some((a, _)) = sel {
                            sel = Some((a, i));
                        }
                    }
                    if response.clicked() {
                        pick = Some(i);
                        sel = match sel {
                            Some((a, _)) if shift => Some((a, i)),
                            _ => Some((i, i)),
                        };
                    }
                    if response.double_clicked() {
                        open = Some(line.hash.clone());
                    }
                    if response.secondary_clicked()
                        && !picked.is_some_and(|(a, b)| (a..=b).contains(&i))
                    {
                        sel = Some((i, i));
                    }
                    response.context_menu(|ui| {
                        ui.set_min_width(200.0);
                        let has_sel = sel.is_some();
                        if ui.add_enabled(has_sel, egui::Button::new("Copy")).clicked() {
                            menu = Some(MenuAction::Copy);
                            ui.close();
                        }
                        if ui.button("Copy file path").clicked() {
                            menu = Some(MenuAction::CopyPath);
                            ui.close();
                        }
                        ui.separator();
                        if ui.button("Open in Remote").clicked() {
                            menu = Some(MenuAction::Remote);
                            ui.close();
                        }
                        if ui.button("Reveal in File Explorer").clicked() {
                            menu = Some(MenuAction::Reveal);
                            ui.close();
                        }
                    });
                }
            });
        code::scrollbar_x(ui, &mut self.offset_x, max_x, visible);
        self.lines_sel = sel;
        self.dragging = dragging;
        if let Some(i) = pick {
            self.selected = Some(i);
        }
        let ctx = ui.ctx().clone();
        let copy_key = ui.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Copy)));
        if copy_key && self.lines_sel.is_some() {
            self.run_menu(&ctx, MenuAction::Copy);
        }
        if let Some(action) = menu {
            self.run_menu(&ctx, action);
        }
        if let Some(hash) = open {
            self.follow(Follow::Diff, hash);
        }
    }
}

impl Feature for BlameView {
    fn show(&mut self, ui: &mut egui::Ui) -> FeatureEvent {
        let ctx = ui.ctx().clone();
        self.poll();
        self.colorize((ui.visuals().dark_mode, crate::theme::theme_revision(&ctx)));
        let p = Palette::of(ui);
        ui.painter().rect_filled(ui.available_rect_before_wrap(), 0.0, p.bg);
        let (dir, name) = widgets::split_path(&self.target.path);
        let (dir, name) = (dir.to_string(), name.to_string());
        let rev = match &self.target.rev {
            None => "Working tree".to_string(),
            Some(r) => match r.strip_suffix('^') {
                Some(h) => format!("Before {}", common::short(h)),
                None => format!("At {}", common::short(r)),
            },
        };
        let context = if dir.is_empty() { rev } else { format!("{dir}   ·   {rev}") };
        let mut back = false;
        let mut history = false;
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            if !self.embedded {
                let close = common::header(ui, &format!("Blame {name}"), &context, true, |ui| {
                    history = ui.button("History").clicked();
                    if !self.back.is_empty() {
                        back = ui.button("Back").clicked();
                    }
                    if self.load.running() || self.follow.running() {
                        ui.spinner();
                    }
                });
                if close {
                    self.events.push(FeatureEvent::Close);
                }
            }
            self.footer(ui);
            self.body(ui);
        });
        if back && let Some(target) = self.back.pop() {
            self.go(target);
        }
        if history {
            let view = HistoryView::new(self.repo.clone(), self.target.path.clone(), &ctx);
            self.events.push(FeatureEvent::Open(Box::new(view)));
        }
        if common::escape(&ctx) {
            if self.lines_sel.is_some() {
                self.lines_sel = None;
            } else if self.selected.is_some() {
                self.selected = None;
            } else if !self.embedded {
                self.events.push(FeatureEvent::Close);
            }
        }
        self.events.next(&ctx)
    }

    fn refresh(&mut self) {
        // Blame of a commit cannot change.
        if self.target.rev.is_none() {
            self.reload();
        }
    }
}

#[cfg(test)]
impl BlameView {
    pub(super) fn idle(&self) -> bool {
        !self.load.running() && !self.coloring.running() && !self.follow.running()
    }

    pub(super) fn line_count(&self) -> usize {
        match &self.data {
            Some(Ok(d)) => d.lines.len(),
            _ => 0,
        }
    }

    pub(super) fn blame_previous(&mut self, line: usize) {
        if let Some(Ok(d)) = &self.data {
            let hash = d.lines[line].hash.clone();
            self.selected = Some(line);
            self.follow(Follow::Previous, hash);
        }
    }
}
