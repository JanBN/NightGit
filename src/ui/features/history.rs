//! History of one file: the commits that touched it and the diff of each.
use crate::ui::widgets::Pointer as _;
use crate::theme::{Radius, TextSize};
use super::common::{self, Events, Task};
use super::{BlameView, DiffTool, Feature, FeatureEvent};
use crate::git::{self, DiffSource, FileRevision};
use crate::theme::Palette;
use crate::ui::fonts::semibold;
use crate::ui::widgets;
use egui::{FontId, Key, Modifiers, Sense, pos2, vec2};
use std::path::PathBuf;

const PAGE: usize = 500;
const ROW: f32 = 44.0;

pub struct HistoryView {
    repo: PathBuf,
    path: String,
    ctx: egui::Context,
    max: usize,
    load: Task<Vec<FileRevision>>,
    revisions: Option<Result<Vec<FileRevision>, String>>,
    /// Selected commit.
    selected: Option<String>,
    diff: Option<DiffTool>,
    scroll_to: bool,
    events: Events,
    embedded: bool,
}

impl HistoryView {
    pub fn new(repo: PathBuf, path: String, ctx: &egui::Context) -> Self {
        let mut view = Self {
            repo,
            path,
            ctx: ctx.clone(),
            max: PAGE,
            load: Task::default(),
            revisions: None,
            selected: None,
            diff: None,
            scroll_to: false,
            events: Events::default(),
            embedded: false,
        };
        view.reload();
        view
    }

    pub fn embedded(mut self) -> Self {
        self.embedded = true;
        self
    }

    pub fn select_hash(&mut self, hash: &str) {
        self.selected = Some(hash.to_string());
        self.scroll_to = true;
        if let Some(i) = self.index() {
            self.select(i);
        }
    }

    pub fn selected_revision(&self) -> Option<&FileRevision> {
        self.index().and_then(|i| self.list().get(i))
    }

    pub fn is_busy(&self) -> bool {
        self.load.running()
    }

    pub fn commit_count(&self) -> Option<usize> {
        match &self.revisions {
            Some(Ok(list)) => Some(list.len()),
            _ => None,
        }
    }

    /// Select this commit once the history has loaded.
    pub(super) fn at(mut self, hash: String) -> Self {
        self.selected = Some(hash);
        self
    }

    fn reload(&mut self) {
        let (repo, path, max) = (self.repo.clone(), self.path.clone(), self.max);
        self.load.start(&self.ctx, move || git::file_history(&repo, &path, max));
    }

    fn list(&self) -> &[FileRevision] {
        match &self.revisions {
            Some(Ok(list)) => list,
            _ => &[],
        }
    }

    fn index(&self) -> Option<usize> {
        let hash = self.selected.as_deref()?;
        self.list().iter().position(|r| r.commit.hash == hash)
    }

    fn select(&mut self, index: usize) {
        let Some(revision) = self.list().get(index) else { return };
        let hash = revision.commit.hash.clone();
        let change = revision.change.clone();
        self.selected = Some(hash.clone());
        let source = DiffSource::Commit(hash);
        self.diff =
            Some(DiffTool::readonly(self.repo.clone(), change, source, &self.ctx).embedded());
    }

    fn poll(&mut self) {
        if let Some(result) = self.load.poll() {
            self.revisions = Some(result);
            let index = self.index();
            if self.diff.is_none() || index.is_none() {
                self.diff = None;
                self.select(index.unwrap_or(0));
                self.scroll_to = true;
            }
        }
    }

    fn commit_list(&mut self, ui: &mut egui::Ui) {
        let p = Palette::of(ui);
        let list = self.list();
        let more = list.len() >= self.max;
        let selected = self.index();
        let mut pick = None;
        let mut load_more = false;
        let mut area = egui::ScrollArea::vertical().auto_shrink([false, false]);
        if self.scroll_to
            && let Some(i) = selected
        {
            let offset = i as f32 * ROW - ui.available_height() / 2.0;
            area = area.vertical_scroll_offset(offset.max(0.0));
        }
        let rows = list.len() + more as usize;
        area.show_rows(ui, ROW, rows, |ui, range| {
            for i in range {
                let (rect, response) =
                    ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::click());
                let response = response.pointer();
                let Some(r) = list.get(i) else {
                    ui.painter().text(
                        rect.center(),
                        egui::Align2::CENTER_CENTER,
                        "Load older commits",
                        FontId::proportional(TextSize::SM),
                        p.accent,
                    );
                    load_more |= response.clicked();
                    continue;
                };
                if selected == Some(i) {
                    ui.painter().rect_filled(rect, Radius::MD, p.selected);
                } else if response.hovered() {
                    ui.painter().rect_filled(rect, Radius::MD, p.hover);
                }
                let width = rect.width() - 40.0;
                widgets::text_line(
                    ui.painter(),
                    pos2(rect.left() + 10.0, rect.top() + 14.0),
                    width,
                    &[(&r.commit.subject, FontId::proportional(TextSize::MD), p.text)],
                );
                let meta = format!(
                    "{}  ·  {}  ·  {}",
                    common::short(&r.commit.hash),
                    r.commit.author,
                    r.commit.date
                );
                widgets::text_line(
                    ui.painter(),
                    pos2(rect.left() + 10.0, rect.top() + 31.0),
                    rect.width() - 20.0,
                    &[(&meta, FontId::proportional(TextSize::XS), p.text_dim)],
                );
                ui.painter().text(
                    pos2(rect.right() - 12.0, rect.top() + 14.0),
                    egui::Align2::CENTER_CENTER,
                    r.change.kind.letter(),
                    semibold(TextSize::SM),
                    widgets::kind_color(&p, r.change.kind),
                );
                let mut hover = format!("{}\n{}", r.commit.subject, r.change.path);
                if let Some(old) = &r.change.old_path {
                    hover.push_str(&format!("\nrenamed from {old}"));
                }
                let response = response.on_hover_text(hover);
                if response.clicked() {
                    pick = Some(i);
                }
            }
        });
        self.scroll_to = false;
        if let Some(i) = pick {
            self.select(i);
        }
        if load_more && !self.load.running() {
            self.max += PAGE;
            self.reload();
        }
    }
}

impl Feature for HistoryView {
    fn show(&mut self, ui: &mut egui::Ui) -> FeatureEvent {
        let ctx = ui.ctx().clone();
        self.poll();
        if !self.embedded && common::keys_free(&ctx) {
            let up = ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::ArrowUp));
            let down = ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::ArrowDown));
            if (up || down)
                && let Some(i) = self.index()
            {
                let next = if up { i.saturating_sub(1) } else { i + 1 };
                if next != i && next < self.list().len() {
                    self.select(next);
                    self.scroll_to = true;
                }
            }
        }
        let p = Palette::of(ui);
        ui.painter().rect_filled(ui.available_rect_before_wrap(), 0.0, p.bg);
        let (dir, name) = widgets::split_path(&self.path);
        let count = match &self.revisions {
            Some(Ok(list)) if dir.is_empty() => format!("{} commit(s)", list.len()),
            Some(Ok(list)) => format!("{dir}   ·   {} commit(s)", list.len()),
            _ => dir.to_string(),
        };
        if !self.embedded {
            let selected = self.index().map(|i| self.list()[i].clone());
            let mut blame = false;
            let mut copy = false;
            let close = ui
                .scope(|ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    common::header(ui, &format!("History of {name}"), &count, true, |ui| {
                        let some = selected.is_some();
                        blame = common::button(ui, some, "Blame at this commit").clicked();
                        copy = common::button(ui, some, "Copy hash").clicked();
                        if self.load.running() {
                            ui.spinner();
                        }
                    })
                })
                .inner;
            if let Some(r) = selected {
                if copy {
                    ctx.copy_text(r.commit.hash.clone());
                    self.events.toast("Commit hash copied");
                }
                if blame {
                    let view = BlameView::new(
                        self.repo.clone(),
                        r.change.path.clone(),
                        Some(r.commit.hash.clone()),
                        &ctx,
                    );
                    self.events.push(FeatureEvent::Open(Box::new(view)));
                }
            }
            if close || common::escape(&ctx) {
                self.events.push(FeatureEvent::Close);
            }
        }
        match &self.revisions {
            None => common::loading(ui),
            Some(Err(e)) => widgets::empty_state(ui, "Could not read the history", e),
            Some(Ok(list)) if list.is_empty() => {
                widgets::empty_state(ui, "No history", "This file has not been committed yet.")
            }
            Some(Ok(_)) => {
                egui::Panel::left("history-commits")
                    .resizable(true)
                    .default_size(300.0)
                    .size_range(200.0..=560.0)
                    .frame(egui::Frame::new().fill(p.panel_bg).inner_margin(6))
                    .show(ui, |ui| self.commit_list(ui));
                let mut inner = FeatureEvent::None;
                egui::CentralPanel::no_frame().show(ui, |ui| {
                    if let Some(diff) = &mut self.diff {
                        // A fresh id per commit keeps scroll positions apart.
                        ui.push_id(&self.selected, |ui| inner = diff.show(ui));
                    }
                });
                if !matches!(inner, FeatureEvent::None) {
                    self.events.push(inner);
                }
            }
        }
        if self.embedded {
            self.events.next(&ctx)
        } else {
            self.events.next(&ctx)
        }
    }

    fn refresh(&mut self) {
        self.reload();
    }
}

#[cfg(test)]
impl HistoryView {
    pub(super) fn idle(&self) -> bool {
        !self.load.running() && self.diff.as_ref().is_none_or(DiffTool::idle)
    }

    pub(super) fn revisions(&self) -> usize {
        self.list().len()
    }
}
