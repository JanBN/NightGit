//! Virtualized commit table: only visible rows are interacted with and painted.
use crate::theme::{Radius, TextSize};
use std::collections::HashMap;
use std::sync::Arc;

use egui::epaint::CubicBezierShape;
use egui::text::{LayoutJob, TextWrapping};
use egui::{
    Align2, Color32, CursorIcon, EventFilter, FontFamily, FontId, Galley, Id, Key, Modifiers, Painter, Pos2,
    Rect, Response, ScrollArea, Sense, Shape, Stroke, StrokeKind, Ui, Vec2, pos2, vec2,
};

use super::GraphAction;
use super::layout::{self, GREY, Layout};
use crate::model::{Commit, CommitSignature, GitRef, RefKind, ResetMode, SignatureKind};
use crate::theme::{LANES, Palette};
use crate::ui::avatars::AvatarCache;

const ROW_H: f32 = 26.0;
const HEADER_H: f32 = 26.0;
const LANE_W: f32 = 14.0;
const GRAPH_PAD: f32 = 14.0;
const GRAPH_AUTO_MAX: f32 = 240.0;
const CELL_PAD: f32 = 8.0;
const MIN_COL: f32 = 44.0;
const MIN_DESC: f32 = 140.0;
const BADGE_H: f32 = 18.0;
const BADGE_ICON_W: f32 = 18.0;
const BADGE_MAX_TEXT: f32 = 180.0;
/// Rows from the end at which more history is requested.
const LOAD_MARGIN: usize = 40;
const FONT: f32 = 13.0;

#[derive(Default, PartialEq)]
enum Selection {
    #[default]
    None,
    Uncommitted,
    Commit(String),
}

#[derive(Clone, Copy)]
enum ScrollReq {
    Offset(f32),
    /// Bring a row to the upper third unless it is already visible.
    Reveal(usize),
    /// Minimal scroll that makes the row visible.
    EnsureVisible(usize),
}

#[derive(Clone, Copy)]
struct Widths {
    /// None = follow the number of lanes.
    graph: Option<f32>,
    date: f32,
    author: f32,
    hash: f32,
}

impl Default for Widths {
    fn default() -> Self {
        Self { graph: None, date: 132.0, author: 140.0, hash: 78.0 }
    }
}

/// Screen x of the column boundaries.
#[derive(Clone, Copy)]
struct Columns {
    /// left, graph|desc, desc|date, date|author, author|commit, right
    x: [f32; 6],
}

impl Columns {
    fn cell(&self, col: usize, top: f32, row_h: f32) -> Rect {
        Rect::from_min_max(pos2(self.x[col], top), pos2(self.x[col + 1], top + row_h))
    }
}

/// What a context menu was opened on.
struct MenuTarget {
    /// None for the uncommitted row.
    hash: Option<String>,
    /// Set when the menu was opened on a ref badge.
    badge: Option<GitRef>,
}

/// What is under the pointer, collected while painting.
#[derive(Default)]
struct Hover {
    /// Index into the commit's refs.
    badge: Option<usize>,
    tooltip: Option<String>,
}

enum GraphDrag {
    Branch(String),
    Commit { hash: String, subject: String },
}

#[derive(Default)]
pub struct GraphView {
    commits: Vec<Commit>,
    layout: Layout,
    head: String,
    uncommitted: usize,
    selection: Selection,
    selected_row: Option<usize>,
    query: String,
    /// One flag per commit while a search is active, empty otherwise.
    matches: Vec<bool>,
    /// Commit indices of the matches, ascending.
    pub has_azure: bool,
    pub has_github: bool,
    found: Vec<usize>,
    /// Position in `found` of the current match.
    current: usize,
    widths: Widths,
    scroll_offset: f32,
    scroll_req: Option<ScrollReq>,
    load_more_sent: bool,
    /// (commit count, last hash) of the data set that last asked for more.
    load_more_key: Option<(usize, String)>,
    menu: Option<MenuTarget>,
    drag: Option<GraphDrag>,
    row_h: f32,
    header_h: f32,
}

impl GraphView {
    fn row_h(&self) -> f32 {
        if self.row_h > 0.0 { self.row_h } else { ROW_H }
    }

    fn header_h(&self) -> f32 {
        if self.header_h > 0.0 { self.header_h } else { HEADER_H }
    }
    /// Replace data. `head` = full HEAD hash, `uncommitted` = changed file count (0 hides the row).
    pub fn set_data(&mut self, commits: Vec<Commit>, head: &str, uncommitted: usize) {
        if self.commits == commits && self.head == head && self.uncommitted == uncommitted {
            self.load_more_sent = false;
            return;
        }
        let row_h = self.row_h();
        let current_match = self.found.get(self.current).map(|&i| self.commits[i].hash.clone());
        // Remember which commit is at the top, so new commits above do not shift the view.
        let anchor = (self.scroll_offset >= 1.0)
            .then(|| {
                let row = (self.scroll_offset / row_h) as usize;
                let c = self.commit_at(row)?;
                Some((c.hash.clone(), self.scroll_offset - row as f32 * row_h))
            })
            .flatten();

        self.commits = commits;
        self.head = head.to_owned();
        self.uncommitted = uncommitted;
        let head_index = self.commits.iter().position(|c| c.hash == self.head);
        self.layout = layout::compute(&self.commits, head_index, uncommitted > 0);
        self.load_more_sent = false;

        if let Some((hash, within)) = anchor
            && let Some(i) = self.commits.iter().position(|c| c.hash == hash)
        {
            self.scroll_req = Some(ScrollReq::Offset((i + self.extra()) as f32 * row_h + within));
        }
        if self.selection == Selection::Uncommitted && uncommitted == 0 {
            self.selection = Selection::None;
        }
        self.selected_row = match &self.selection {
            Selection::None => None,
            Selection::Uncommitted => Some(0),
            Selection::Commit(h) => {
                self.commits.iter().position(|c| &c.hash == h).map(|i| i + self.extra())
            }
        };
        self.update_matches();
        self.current = current_match
            .and_then(|h| self.found.iter().position(|&i| self.commits[i].hash == h))
            .unwrap_or(self.current.min(self.found.len().saturating_sub(1)));
    }

    /// Case-insensitive filter/highlight over subject, author, hash, ref names.
    pub fn set_search(&mut self, query: &str) {
        let query = query.trim().to_lowercase();
        if query == self.query {
            return;
        }
        self.query = query;
        self.update_matches();
        self.current = 0;
        self.reveal_match();
    }

    /// Move to the next / previous match, wrapping around.
    pub fn search_step(&mut self, forward: bool) {
        let n = self.found.len();
        if n > 0 {
            self.current = (self.current + if forward { 1 } else { n - 1 }) % n;
            self.reveal_match();
        }
    }

    /// (current match, 1-based, 0 if none; total matches).
    pub fn search_info(&self) -> (usize, usize) {
        let n = self.found.len();
        (if n == 0 { 0 } else { self.current + 1 }, n)
    }

    pub fn clear_selection(&mut self) {
        self.selection = Selection::None;
        self.selected_row = None;
    }

    pub fn jump_to_head(&mut self) -> Option<String> {
        let head = self.head.clone();
        if head.is_empty() {
            return None;
        }
        let idx = self.commits.iter().position(|c| c.hash == head)?;
        let row = idx + self.extra();
        self.selection = Selection::Commit(head.clone());
        self.selected_row = Some(row);
        self.scroll_req = Some(ScrollReq::Reveal(row));
        Some(head)
    }

    pub fn show(
        &mut self,
        ui: &mut Ui,
        avatars: &mut AvatarCache,
        signatures: &HashMap<String, CommitSignature>,
    ) -> Option<GraphAction> {
        let m = crate::theme::metrics(ui);
        self.row_h = m.graph_row_h;
        self.header_h = m.graph_header_h;
        let header_h = self.header_h();
        let pal = Palette::of(ui);
        let id = ui.make_persistent_id("commit_graph_rows");
        let area = ui.available_rect_before_wrap();
        ui.painter().rect_filled(area, 0.0, pal.bg);

        let mut action = None;
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing = Vec2::ZERO;
            let header = Rect::from_min_size(area.min, vec2(area.width(), header_h));
            ui.allocate_rect(header, Sense::hover());
            // Rows stop short of the scroll bar so the last column is never covered.
            let bar = ui.spacing().scroll.allocated_width().max(10.0);
            let cols = self.columns(area.left(), area.width() - bar);
            self.header(ui, header, &cols, &pal);

            let view_h = (area.height() - header_h).max(0.0);
            action = self.keyboard(ui, id, view_h);

            if self.rows() == 0 {
                ui.painter().text(
                    area.center(),
                    Align2::CENTER_CENTER,
                    "No commits",
                    FontId::proportional(TextSize::MD),
                    pal.text_dim,
                );
                return;
            }

            let mut scroll = ScrollArea::vertical()
                .id_salt("commit_graph_scroll")
                .auto_shrink(false);
            if let Some(offset) = self.take_scroll(view_h) {
                scroll = scroll.vertical_scroll_offset(offset);
            }
            let out = scroll.show_viewport(ui, |ui, viewport| {
                self.body(ui, viewport, id, &cols, &pal, avatars, signatures)
            });
            self.scroll_offset = out.state.clamped_offset().y;
            action = action.take().or(out.inner);
        });
        action
    }
}

impl GraphView {
    /// Number of rows above the first commit.
    fn extra(&self) -> usize {
        usize::from(self.uncommitted > 0)
    }

    fn rows(&self) -> usize {
        self.layout.nodes.len()
    }

    fn commit_at(&self, row: usize) -> Option<&Commit> {
        self.commits.get(row.checked_sub(self.extra())?)
    }

    fn update_matches(&mut self) {
        self.matches.clear();
        self.found.clear();
        if self.query.is_empty() {
            return;
        }
        let q = self.query.as_str();
        self.matches.extend(self.commits.iter().map(|c| {
            contains_ci(&c.subject, q)
                || contains_ci(&c.author, q)
                || c.hash.get(..q.len()).is_some_and(|p| p.eq_ignore_ascii_case(q))
                || c.refs.iter().any(|r| contains_ci(&r.name, q))
        }));
        let hits = self.matches.iter().enumerate().filter(|&(_, &m)| m).map(|(i, _)| i);
        self.found.extend(hits);
    }

    fn reveal_match(&mut self) {
        if let Some(&i) = self.found.get(self.current) {
            self.scroll_req = Some(ScrollReq::Reveal(i + self.extra()));
        }
    }

    fn select(&mut self, row: usize) -> GraphAction {
        self.selected_row = Some(row);
        match self.commit_at(row).map(|c| c.hash.clone()) {
            Some(hash) => {
                self.selection = Selection::Commit(hash.clone());
                GraphAction::SelectCommit(hash)
            }
            None => {
                self.selection = Selection::Uncommitted;
                GraphAction::SelectUncommitted
            }
        }
    }

    fn keyboard(&mut self, ui: &mut Ui, id: Id, view_h: f32) -> Option<GraphAction> {
        let rows = self.rows();
        let (focused, modal) = ui.memory(|m| (m.focused(), m.top_modal_layer().is_some()));
        let mine = focused == Some(id) || (focused.is_none() && self.selected_row.is_some());
        if rows == 0 || modal || !mine || ui.ctx().any_popup_open() {
            return None;
        }
        let row_h = self.row_h();
        let page = ((view_h / row_h) as isize - 1).max(1);
        let all = rows as isize;
        let step = ui.input_mut(|i| {
            let vim_g = i.consume_key(Modifiers::SHIFT, Key::G).then_some(all);
            vim_g.or_else(|| {
                [
                    (Key::ArrowUp, -1),
                    (Key::ArrowDown, 1),
                    (Key::K, -1),
                    (Key::J, 1),
                    (Key::PageUp, -page),
                    (Key::PageDown, page),
                    (Key::Home, -all),
                    (Key::End, all),
                ]
                .into_iter()
                .find(|&(key, _)| i.consume_key(Modifiers::NONE, key))
                .map(|(_, step)| step)
            })
        })?;
        let row = match self.selected_row {
            Some(r) => r.saturating_add_signed(step),
            None => (self.scroll_offset / row_h).ceil() as usize,
        }
        .min(rows - 1);
        self.scroll_req = Some(ScrollReq::EnsureVisible(row));
        (self.selected_row != Some(row)).then(|| self.select(row))
    }

    fn take_scroll(&mut self, view_h: f32) -> Option<f32> {
        let row_h = self.row_h();
        let current = self.scroll_offset;
        let max = (self.rows() as f32 * row_h - view_h).max(0.0);
        let target = match self.scroll_req.take()? {
            ScrollReq::Offset(y) => y,
            ScrollReq::Reveal(row) => {
                let y = row as f32 * row_h;
                if y >= current && y + row_h <= current + view_h {
                    return None;
                }
                y - view_h / 3.0
            }
            ScrollReq::EnsureVisible(row) => {
                let y = row as f32 * row_h;
                if y < current {
                    y
                } else if y + row_h > current + view_h {
                    y + row_h - view_h
                } else {
                    return None;
                }
            }
        };
        Some(target.clamp(0.0, max))
    }

    fn columns(&self, left: f32, width: f32) -> Columns {
        let w = self.widths;
        let auto = (GRAPH_PAD * 2.0 + self.layout.lanes.saturating_sub(1) as f32 * LANE_W)
            .clamp(56.0, GRAPH_AUTO_MAX.min(width * 0.35).max(56.0));
        let graph = w.graph.unwrap_or(auto).min((width - MIN_DESC).max(MIN_COL));
        // On narrow windows the metadata columns shrink before the description vanishes.
        let meta = w.date + w.author + w.hash;
        let scale = ((width - graph - MIN_DESC) / meta).clamp(0.0, 1.0);
        let right = left + width;
        let x4 = right - w.hash * scale;
        let x3 = x4 - w.author * scale;
        let x2 = x3 - w.date * scale;
        let x1 = left + graph;
        Columns { x: [left, x1, x2.max(x1), x3.max(x1), x4.max(x1), right] }
    }

    fn header(&mut self, ui: &mut Ui, rect: Rect, cols: &Columns, pal: &Palette) {
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0.0, pal.panel_bg);
        painter.hline(rect.x_range(), rect.bottom() - 0.5, Stroke::new(1.0, pal.border));
        for (i, title) in ["Graph", "Description", "Date", "Author", "Commit"].iter().enumerate() {
            let width = cols.x[i + 1] - cols.x[i] - CELL_PAD * 2.0;
            if width > 4.0 {
                let g = elided_in(&painter, title, bold_font(&painter, 12.0), pal.text_dim, width);
                let pos = pos2(cols.x[i] + CELL_PAD, rect.center().y - g.size().y / 2.0);
                painter.galley(pos, g, pal.text_dim);
            }
        }
        for i in 1..5 {
            let x = cols.x[i];
            let handle = Rect::from_x_y_ranges(x - 3.0..=x + 3.0, rect.y_range());
            let resp = ui.interact(handle, ui.scope_id().with(("graph_col", i)), Sense::click_and_drag());
            let active = resp.hovered() || resp.dragged();
            if active {
                ui.set_cursor_icon(CursorIcon::ResizeHorizontal);
            }
            let color = if active { pal.accent } else { pal.border };
            painter.vline(x, rect.top() + 5.0..=rect.bottom() - 5.0, Stroke::new(1.0, color));

            if i == 1 && resp.double_clicked() {
                self.widths.graph = None;
            }
            let dx = resp.drag_delta().x;
            if dx != 0.0 {
                // Start from what is on screen, which may be narrower than the stored width.
                let width = |c: usize| cols.x[c + 1] - cols.x[c];
                let (desc, date, author, hash) = (width(1), width(2), width(3), width(4));
                // Move a boundary between two columns without crushing either.
                let shift = |left: f32, right: f32, min_left: f32| {
                    dx.max((min_left - left).min(0.0)).min((right - MIN_COL).max(0.0))
                };
                let w = &mut self.widths;
                if i == 1 {
                    w.graph = Some((width(0) + dx).max(MIN_COL));
                    continue;
                }
                (w.date, w.author, w.hash) = (date, author, hash);
                match i {
                    2 => w.date = date - shift(desc, date, MIN_DESC),
                    3 => {
                        let d = shift(date, author, MIN_COL);
                        (w.date, w.author) = (date + d, author - d);
                    }
                    _ => {
                        let d = shift(author, hash, MIN_COL);
                        (w.author, w.hash) = (author + d, hash - d);
                    }
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn body(
        &mut self,
        ui: &mut Ui,
        viewport: Rect,
        id: Id,
        cols: &Columns,
        pal: &Palette,
        avatars: &mut AvatarCache,
        signatures: &HashMap<String, CommitSignature>,
    ) -> Option<GraphAction> {
        let row_h = self.row_h();
        let rows = self.rows();
        ui.set_height(rows as f32 * row_h);
        ui.set_width(ui.available_width());
        let top = ui.max_rect().top();
        let first = ((viewport.min.y / row_h).max(0.0) as usize).min(rows - 1);
        let end = ((viewport.max.y / row_h).ceil().max(0.0) as usize).min(rows);

        let response = ui.interact(ui.clip_rect(), id, Sense::click_and_drag());
        let row_at = |p: Pos2| {
            let r = ((p.y - top) / row_h).floor();
            (r >= 0.0 && (r as usize) < rows).then_some(r as usize)
        };
        let pointer = response.hover_pos();
        let hovered_row = pointer.and_then(row_at);
        let menu = self.menu.as_ref().filter(|_| response.context_menu_opened());
        let current_row = self.found.get(self.current).map(|&i| i + self.extra());

        // Row backgrounds go below the graph lines.
        let painter = ui.painter().clone();
        for row in first..end {
            let rect = Rect::from_x_y_ranges(
                cols.x[0]..=cols.x[5],
                top + row as f32 * row_h..=top + (row + 1) as f32 * row_h,
            );
            let commit = self.commit_at(row);
            let matched =
                commit.is_some() && self.matches.get(row - self.extra()).is_some_and(|&m| m);
            let is_menu = menu.is_some_and(|m| m.hash.as_ref() == commit.map(|c| &c.hash));
            let fill = if self.selected_row == Some(row) {
                Some(pal.selected)
            } else if hovered_row == Some(row) || is_menu {
                Some(pal.hover)
            } else {
                let strength = if current_row == Some(row) { 0.28 } else { 0.10 };
                matched.then(|| pal.accent.gamma_multiply(strength))
            };
            if let Some(fill) = fill {
                painter.rect_filled(rect, 0.0, fill);
            }
            if matched {
                let mark = Rect::from_min_size(rect.min, vec2(3.0, row_h));
                painter.rect_filled(mark, 0.0, pal.accent);
            }
        }

        self.paint_graph(&painter, cols, top, first, end, pal);

        let mut hover = Hover::default();
        for row in first..end {
            let y = top + row as f32 * row_h;
            let pointer = pointer.filter(|_| hovered_row == Some(row));
            self.paint_row(
                ui.ctx(),
                &painter,
                cols,
                row,
                y,
                pointer,
                &mut hover,
                pal,
                avatars,
                signatures,
            );
        }

        if response.hovered() && hovered_row.is_some() {
            ui.set_cursor_icon(CursorIcon::PointingHand);
        }

        let mut action = None;
        if response.clicked() || response.secondary_clicked() {
            response.request_focus();
        }
        if response.has_focus() {
            let filter = EventFilter { vertical_arrows: true, ..Default::default() };
            ui.memory_mut(|m| m.set_focus_lock_filter(id, filter));
        }
        if let Some(row) = response.interact_pointer_pos().and_then(row_at) {
            let badge = hover.badge.and_then(|b| self.commit_at(row)?.refs.get(b));
            if response.double_clicked()
                && let Some(r) = badge
                && matches!(r.kind, RefKind::LocalBranch | RefKind::RemoteBranch)
            {
                action = Some(GraphAction::Checkout(r.name.clone()));
            } else if response.clicked() {
                action = Some(self.select(row));
            }
            if response.secondary_clicked() {
                let commit = self.commit_at(row);
                let badge = hover.badge.and_then(|b| commit?.refs.get(b));
                self.menu = Some(MenuTarget {
                    hash: commit.map(|c| c.hash.clone()),
                    badge: badge.cloned(),
                });
            }
        }

        if let Some(menu_action) = self.context_menu(&response) {
            action = Some(menu_action);
        }

        // Drag-and-drop: branch onto HEAD (Merge / Shift=Rebase), commit onto HEAD (Cherry-pick).
        if response.drag_started()
            && let Some(row) = response.interact_pointer_pos().and_then(row_at)
            && let Some(commit) = self.commit_at(row)
        {
            let badge = hover.badge.and_then(|b| commit.refs.get(b));
            if let Some(r) = badge
                && matches!(r.kind, RefKind::LocalBranch | RefKind::RemoteBranch)
            {
                self.drag = Some(GraphDrag::Branch(r.name.clone()));
            } else {
                self.drag = Some(GraphDrag::Commit {
                    hash: commit.hash.clone(),
                    subject: commit.subject.clone(),
                });
            }
        }
        if let Some(drag) = &self.drag {
            let over_head = hovered_row
                .and_then(|r| self.commit_at(r))
                .is_some_and(|c| c.hash == self.head);
            let valid_target = match drag {
                GraphDrag::Branch(src) => {
                    over_head
                        && hovered_row
                            .and_then(|r| self.commit_at(r))
                            .is_some_and(|c| !c.refs.iter().any(|r| r.kind == RefKind::Head && r.name == *src))
                }
                GraphDrag::Commit { hash, .. } => over_head && *hash != self.head,
            };
            if valid_target && let Some(row) = hovered_row {
                let rect = Rect::from_x_y_ranges(
                    cols.x[0]..=cols.x[5],
                    top + row as f32 * ROW_H..=top + (row + 1) as f32 * ROW_H,
                );
                painter.rect_stroke(rect, Radius::SM, Stroke::new(1.5, pal.accent), StrokeKind::Inside);
            }
            if let Some(pos) = ui.ctx().pointer_latest_pos() {
                let shift = ui.input(|i| i.modifiers.shift);
                let pill = match drag {
                    GraphDrag::Branch(name) if valid_target => {
                        if shift {
                            format!("Rebase current branch onto {name}")
                        } else {
                            format!("Merge {name} into current branch (Shift = Rebase)")
                        }
                    }
                    GraphDrag::Branch(name) => format!("Drag {name} onto HEAD to Merge / Rebase"),
                    GraphDrag::Commit { hash, .. } if valid_target => {
                        format!("Cherry-pick {} onto current branch", short(hash))
                    }
                    GraphDrag::Commit { hash, subject } => {
                        format!("{} · {}", short(hash), subject.chars().take(28).collect::<String>())
                    }
                };
                egui::Area::new(ui.scope_id().with("graph-drag-pill"))
                    .order(egui::Order::Tooltip)
                    .fixed_pos(pos + vec2(12.0, 12.0))
                    .interactable(false)
                    .show(ui.ctx(), |ui| {
                        egui::Frame::popup(ui.style()).show(ui, |ui| {
                            ui.label(egui::RichText::new(pill).small().color(pal.text));
                        });
                    });
            }
            if ui.input(|i| i.pointer.any_released()) {
                if valid_target {
                    let shift = ui.input(|i| i.modifiers.shift);
                    action = Some(match drag {
                        GraphDrag::Branch(name) => {
                            if shift {
                                GraphAction::Rebase(name.clone())
                            } else {
                                GraphAction::Merge(name.clone())
                            }
                        }
                        GraphDrag::Commit { hash, .. } => GraphAction::CherryPick(hash.clone()),
                    });
                }
                self.drag = None;
            }
        }
        // Ask for more history once the end is near, if there is more to be had.
        if action.is_none()
            && !self.load_more_sent
            && self.layout.truncated
            && end + LOAD_MARGIN >= rows
            && let Some(last) = self.commits.last()
        {
            self.load_more_sent = true;
            let key = (self.commits.len(), last.hash.clone());
            // The same window again means loading more did not help; do not loop.
            if self.load_more_key.as_ref() != Some(&key) {
                self.load_more_key = Some(key);
                action = Some(GraphAction::LoadMore);
            }
        }
        if let Some(text) = hover.tooltip
            && !response.context_menu_opened()
        {
            response.on_hover_text_at_pointer(text);
        }
        action
    }

    fn context_menu(&self, response: &Response) -> Option<GraphAction> {
        let target = self.menu.as_ref()?;
        let mut action = None;
        // The closure only runs while the menu is open, so the lookup costs nothing otherwise.
        response.context_menu(|ui| {
            ui.set_min_width(220.0);
            let Some(hash) = &target.hash else {
                item(ui, &mut action, "Stash changes", GraphAction::Stash);
                return;
            };
            let Some(commit) = self.commits.iter().find(|c| &c.hash == hash) else {
                ui.close();
                return;
            };
            match &target.badge {
                Some(r) if has_menu(r) => ref_menu(ui, r, &mut action),
                _ => commit_menu(ui, commit, commit.hash == self.head, self.has_azure, self.has_github, &mut action),
            }
        });
        action
    }

    fn paint_graph(
        &self,
        painter: &Painter,
        cols: &Columns,
        top: f32,
        first: usize,
        end: usize,
        pal: &Palette,
    ) {
        let mut clip = painter.clip_rect();
        clip.max.x = clip.max.x.min(cols.x[1]);
        let painter = painter.with_clip_rect(clip);
        let row_h = self.row_h();
        let x = |lane: u16| cols.x[0] + GRAPH_PAD + f32::from(lane) * LANE_W;
        let center = |row: usize| top + row as f32 * row_h + row_h / 2.0;

        // The gap above the first visible row reaches into it.
        for row in first.saturating_sub(1)..end {
            let (y0, y1) = (center(row), center(row + 1));
            for s in self.layout.segments(row) {
                let (x0, x1) = (x(s.from), x(s.to));
                if x0.min(x1) > clip.right() {
                    continue;
                }
                let stroke = Stroke::new(2.0, lane_color(s.color, pal));
                if s.color == GREY && s.from == s.to {
                    let line = [pos2(x0, y0), pos2(x1, y1)];
                    painter.extend(Shape::dashed_line(&line, stroke, 4.0, 2.5));
                } else if s.from == s.to {
                    painter.line_segment([pos2(x0, y0), pos2(x1, y1)], stroke);
                } else {
                    let bend = row_h * 0.8;
                    painter.add(Shape::CubicBezier(CubicBezierShape::from_points_stroke(
                        [pos2(x0, y0), pos2(x0, y0 + bend), pos2(x1, y1 - bend), pos2(x1, y1)],
                        false,
                        Color32::TRANSPARENT,
                        stroke,
                    )));
                }
            }
        }
        for row in first..end {
            let node = self.layout.nodes[row];
            let at = pos2(x(node.lane), center(row));
            let c = lane_color(node.color, pal);
            let is_head = self.commit_at(row).is_some_and(|c| c.hash == self.head);
            if node.color == GREY || is_head {
                painter.circle(at, 4.0, pal.bg, Stroke::new(2.0, c));
            } else {
                painter.circle(at, 4.0, c, Stroke::new(1.0, pal.bg));
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_row(
        &self,
        ctx: &egui::Context,
        painter: &Painter,
        cols: &Columns,
        row: usize,
        top: f32,
        pointer: Option<Pos2>,
        hover: &mut Hover,
        pal: &Palette,
        avatars: &mut AvatarCache,
        signatures: &HashMap<String, CommitSignature>,
    ) {
        let row_h = self.row_h();
        let cell = |col: usize| cols.cell(col, top, row_h);
        let Some(commit) = self.commit_at(row) else {
            let text = format!("Uncommitted Changes ({})", self.uncommitted);
            let color = if self.matches.is_empty() { pal.text } else { faded(pal.text) };
            text_cell(painter, cell(1), &text, color, true, pointer, hover);
            text_cell(painter, cell(3), "*", pal.text_dim, false, None, hover);
            text_cell(painter, cell(4), "*", pal.text_dim, false, None, hover);
            return;
        };

        let dimmed = self.matches.get(row - self.extra()).is_some_and(|&m| !m);
        let fade = |c: Color32| if dimmed { faded(c) } else { c };
        let merge = commit.parents.len() > 1;
        let main = fade(if merge { pal.text_dim } else { pal.text });
        let meta = fade(pal.text_dim);

        // Badges, then the subject in what is left.
        let desc = cell(1);
        let clipped = painter.with_clip_rect(painter.clip_rect().intersect(desc));
        let lane = fade(lane_color(self.layout.nodes[row].color, pal));
        let mut x = desc.left() + CELL_PAD;
        let badge_limit = desc.left() + desc.width() * 0.65;
        let badge_h = BADGE_H.min((row_h - 3.0).max(14.0));
        let badge_top = top + (row_h - badge_h) / 2.0;
        // The current branch comes first so it is never folded away.
        let refs = &commit.refs;
        let current = refs.iter().enumerate().filter(|(_, r)| r.kind == RefKind::Head);
        let others = refs.iter().enumerate().filter(|(_, r)| r.kind != RefKind::Head);
        let mut shown = 0;
        for (i, r) in current.chain(others) {
            // Drawn as part of its local branch's badge.
            if local_of(refs, r).is_some() {
                continue;
            }
            let name_w = (badge_limit - x - BADGE_ICON_W - 12.0).clamp(40.0, BADGE_MAX_TEXT);
            let font = if r.kind == RefKind::Head {
                bold_font(&clipped, 11.5)
            } else {
                FontId::proportional(TextSize::SM)
            };
            let name = elided_in(&clipped, &r.name, font, fade(pal.text), name_w);
            // (ref index, remote name) of every remote at the same commit as this branch.
            let remotes: Vec<_> = refs
                .iter()
                .enumerate()
                .filter(|(_, remote)| local_of(refs, remote).is_some_and(|l| std::ptr::eq(l, r)))
                .map(|(k, remote)| {
                    let prefix = remote.name.split_once('/').map_or("", |p| p.0);
                    (k, elided(&clipped, prefix, 11.5, meta, 80.0))
                })
                .collect();
            let extra: f32 = remotes.iter().map(|(_, g)| g.size().x + 11.0).sum();
            let w = BADGE_ICON_W + name.size().x + 12.0 + extra;
            if x > desc.left() + CELL_PAD && x + w > badge_limit {
                break;
            }
            let folded = remotes.len();
            let rect = Rect::from_min_size(pos2(x, badge_top), vec2(w, BADGE_H));
            let split = x + BADGE_ICON_W + name.size().x + 12.0;
            badge(&clipped, rect, r.kind, name, lane, fade(pal.text), pal);
            let over = pointer.filter(|&p| rect.contains(p) && desc.contains(p));
            if over.is_some() {
                hover.badge = Some(i);
                hover.tooltip = Some(ref_title(r));
            }
            let mut left = split;
            for (k, prefix) in remotes {
                let right = left + prefix.size().x + 11.0;
                clipped.vline(left, rect.y_range().shrink(2.0), Stroke::new(1.0, lane));
                let at = pos2(left + 6.0, rect.center().y - prefix.size().y / 2.0);
                clipped.galley(at, prefix, meta);
                if over.is_some_and(|p| p.x >= left && p.x < right) {
                    hover.badge = Some(k);
                    hover.tooltip = Some(ref_title(&refs[k]));
                }
                left = right;
            }
            x = rect.right() + 5.0;
            shown += 1 + folded;
        }
        let hidden = commit.refs.len() - shown;
        if hidden > 0 {
            let galley = elided(&clipped, &format!("+{hidden}"), 11.5, meta, 60.0);
            let rect = Rect::from_min_size(
                pos2(x, badge_top),
                vec2(galley.size().x + 10.0, BADGE_H),
            );
            clipped.rect_stroke(rect, Radius::SM, Stroke::new(1.0, pal.border), StrokeKind::Inside);
            clipped.galley(rect.center() - galley.size() / 2.0, galley, meta);
            if pointer.is_some_and(|p| rect.contains(p) && desc.contains(p)) {
                let names: Vec<_> = commit.refs.iter().map(ref_title).collect();
                hover.tooltip = Some(names.join("\n"));
            }
            x = rect.right() + 5.0;
        }
        let subject = Rect::from_min_max(pos2((x - CELL_PAD).min(desc.right()), top), desc.max);
        // Badges keep their own tooltip.
        let subject_pointer = pointer.filter(|p| p.x >= x);
        text_cell(painter, subject, &commit.subject, main, false, subject_pointer, hover);

        text_cell(painter, cell(2), &commit.date, meta, false, pointer, hover);
        let author_rect = cell(3);
        let av_r = ((row_h - 8.0) * 0.5).clamp(5.5, 7.5);
        let author_text_rect = if author_rect.width() > 36.0 {
            let av_center = pos2(author_rect.left() + CELL_PAD + av_r, author_rect.center().y);
            avatars.draw(painter, ctx, &commit.author, &commit.email, av_center, av_r);
            Rect::from_min_max(
                pos2(author_rect.left() + CELL_PAD + av_r * 2.0 + 5.0, author_rect.top()),
                author_rect.max,
            )
        } else {
            author_rect
        };
        if text_cell(painter, author_text_rect, &commit.author, meta, false, pointer, hover) {
            hover.tooltip = Some(format!("{} <{}>", commit.author, commit.email));
        }
        let hash = cell(4);
        if hash.width() > CELL_PAD * 2.0 {
            let galley = painter.layout_no_wrap(
                short(&commit.hash).to_owned(),
                FontId::monospace(TextSize::SM),
                meta,
            );
            let hash_x = hash.left() + CELL_PAD;
            let hash_w = galley.size().x;
            painter.with_clip_rect(painter.clip_rect().intersect(hash)).galley(
                pos2(hash_x, hash.center().y - galley.size().y / 2.0 + 1.5),
                galley,
                meta,
            );
            if let Some(sig) = signatures.get(&commit.hash)
                && sig.kind.is_signed()
                && hash.width() > hash_w + CELL_PAD * 2.0 + 12.0
            {
                let sig_col = match sig.kind {
                    SignatureKind::Good => fade(pal.added),
                    SignatureKind::Unknown | SignatureKind::Expired => fade(pal.modified),
                    SignatureKind::Bad | SignatureKind::Revoked | SignatureKind::Error => {
                        fade(pal.deleted)
                    }
                    SignatureKind::None => meta,
                };
                let dot_center = pos2(hash_x + hash_w + 8.0, hash.center().y);
                painter.circle_filled(dot_center, 3.5, sig_col);
            }
            if pointer.is_some_and(|p| hash.contains(p)) {
                if let Some(sig) = signatures.get(&commit.hash).filter(|s| s.kind.is_signed()) {
                    hover.tooltip = Some(format!(
                        "{}\n{} ({})",
                        commit.hash,
                        sig.kind.label(),
                        if sig.signer.is_empty() { &sig.key_id } else { &sig.signer }
                    ));
                } else {
                    hover.tooltip = Some(commit.hash.clone());
                }
            }
        }
    }
}

/// The local branch a remote-tracking ref is combined with: "origin/x" next to "x".
fn local_of<'a>(refs: &'a [GitRef], remote: &GitRef) -> Option<&'a GitRef> {
    if remote.kind != RefKind::RemoteBranch {
        return None;
    }
    let (_, branch) = remote.name.split_once('/')?;
    refs.iter()
        .find(|r| matches!(r.kind, RefKind::Head | RefKind::LocalBranch) && r.name == branch)
}

/// Stashes and a detached HEAD have no ref operations; they get the commit menu.
fn has_menu(r: &GitRef) -> bool {
    r.kind != RefKind::Stash && !(r.kind == RefKind::Head && r.name == "HEAD")
}

fn item(ui: &mut Ui, out: &mut Option<GraphAction>, label: &str, action: GraphAction) {
    if ui.button(label).clicked() {
        *out = Some(action);
        ui.close();
    }
}

fn copy_item(ui: &mut Ui, label: &str, text: &str) {
    if ui.button(label).clicked() {
        ui.ctx().copy_text(text.to_owned());
        ui.close();
    }
}

fn ref_menu(ui: &mut Ui, r: &GitRef, out: &mut Option<GraphAction>) {
    use GraphAction as A;
    let name = || r.name.clone();
    ui.label(egui::RichText::new(&r.name).weak());
    match r.kind {
        RefKind::LocalBranch => {
            item(ui, out, "Checkout", A::Checkout(name()));
            item(ui, out, "Rename…", A::RenameBranch(name()));
            item(ui, out, "Delete…", A::DeleteBranch(name()));
            ui.separator();
            item(ui, out, "Merge into current branch", A::Merge(name()));
            item(ui, out, "Rebase current branch onto", A::Rebase(name()));
        }
        // The checked-out branch cannot be checked out, deleted or merged into itself.
        RefKind::Head => item(ui, out, "Rename…", A::RenameBranch(name())),
        RefKind::RemoteBranch => {
            item(ui, out, "Checkout", A::Checkout(name()));
            item(ui, out, "Merge into current branch", A::Merge(name()));
            item(ui, out, "Delete remote branch…", A::DeleteRemoteBranch(name()));
        }
        RefKind::Tag => item(ui, out, "Delete tag…", A::DeleteTag(name())),
        RefKind::Stash => {}
    }
    ui.separator();
    copy_item(ui, "Copy name", &r.name);
}

fn commit_menu(ui: &mut Ui, c: &Commit, is_head: bool, has_azure: bool, has_github: bool, out: &mut Option<GraphAction>) {
    use GraphAction as A;
    let hash = || c.hash.clone();
    item(ui, out, "Create tag…", A::CreateTag(hash()));
    item(ui, out, "Create branch here…", A::CreateBranchAt(hash()));
    ui.separator();
    for r in &c.refs {
        if matches!(r.kind, RefKind::LocalBranch | RefKind::RemoteBranch) {
            item(ui, out, &format!("Checkout {}", r.name), A::Checkout(r.name.clone()));
        }
    }
    item(ui, out, &format!("Checkout commit {}", short(&c.hash)), A::Checkout(hash()));
    ui.add_enabled_ui(!is_head, |ui| item(ui, out, "Cherry-pick", A::CherryPick(hash())));
    item(ui, out, "Revert", A::Revert(hash()));
    ui.add_enabled_ui(!is_head, |ui| {
        item(ui, out, "Merge into current branch", A::Merge(hash()));
        item(ui, out, "Rebase current branch onto this", A::Rebase(hash()));
    });
    // The editor rewrites `parent..HEAD`; a root commit has no parent to start from.
    if let Some(parent) = c.parents.first() {
        item(ui, out, "Interactive rebase from here…", A::InteractiveRebase(parent.clone()));
    }
    ui.add_enabled_ui(!is_head, |ui| {
        item(ui, out, "Compare with current branch", A::Compare(hash()));
    });
    ui.menu_button("Reset current branch to this", |ui| {
        item(ui, out, "Soft (keep index and files)", A::Reset(hash(), ResetMode::Soft));
        item(ui, out, "Mixed (keep files)", A::Reset(hash(), ResetMode::Mixed));
        item(ui, out, "Hard (discard changes)…", A::Reset(hash(), ResetMode::Hard));
    });
    ui.separator();
    copy_item(ui, "Copy hash", &c.hash);
    copy_item(ui, "Copy subject", &c.subject);
    if has_azure {
        ui.separator();
        item(ui, out, "Open commit in Azure DevOps", A::OpenCommitOnAzure(hash()));
        item(ui, out, "Copy Azure DevOps link", A::CopyAzureCommitLink(hash()));
    }
    if has_github {
        ui.separator();
        item(ui, out, "Open commit on GitHub", A::OpenCommitOnGitHub(hash()));
        item(ui, out, "Copy GitHub link", A::CopyGitHubCommitLink(hash()));
    }
}

fn lane_color(color: u8, pal: &Palette) -> Color32 {
    if color == GREY { pal.text_dim } else { LANES[usize::from(color) % LANES.len()] }
}

/// Paints one elided line of text. Returns true when the pointer is over the cell.
fn text_cell(
    painter: &Painter,
    cell: Rect,
    text: &str,
    color: Color32,
    bold: bool,
    pointer: Option<Pos2>,
    hover: &mut Hover,
) -> bool {
    let width = cell.width() - CELL_PAD * 2.0;
    if width <= 4.0 {
        return false;
    }
    let font = if bold {
        bold_font(painter, FONT)
    } else {
        FontId::proportional(FONT)
    };
    let galley = elided_in(painter, text, font, color, width);
    let over = pointer.is_some_and(|p| cell.contains(p));
    if over && galley.elided {
        hover.tooltip = Some(text.to_owned());
    }
    let painter = painter.with_clip_rect(painter.clip_rect().intersect(cell));
    let pos = pos2(cell.left() + CELL_PAD, cell.center().y - galley.size().y / 2.0);
    painter.galley(pos, galley, color);
    over
}

fn elided(painter: &Painter, text: &str, size: f32, color: Color32, width: f32) -> Arc<Galley> {
    elided_in(painter, text, FontId::proportional(size), color, width)
}

fn elided_in(
    painter: &Painter,
    text: &str,
    font: FontId,
    color: Color32,
    width: f32,
) -> Arc<Galley> {
    let mut job = LayoutJob::simple_singleline(text.to_owned(), font, color);
    job.wrap = TextWrapping::truncate_at_width(width);
    painter.layout_job(job)
}

/// The app's "semibold" family when it is installed (laying out an unknown family panics).
fn bold_font(painter: &Painter, size: f32) -> FontId {
    let family = FontFamily::Name("semibold".into());
    let known = painter
        .ctx()
        .fonts(|f| f.definitions().families.contains_key(&family));
    if known {
        FontId::new(size, family)
    } else {
        FontId::proportional(size)
    }
}

/// Ref label: colored icon tab on the left, name on a tinted body.
fn badge(
    painter: &Painter,
    rect: Rect,
    kind: RefKind,
    name: Arc<Galley>,
    color: Color32,
    text: Color32,
    _pal: &Palette,
) {
    let current = kind == RefKind::Head;
    painter.rect_filled(rect, Radius::SM, color.gamma_multiply(if current { 0.22 } else { 0.10 }));
    let tab = Rect::from_min_size(rect.min, vec2(BADGE_ICON_W, rect.height()));
    let radius = egui::CornerRadius { nw: 4, sw: 4, ne: 0, se: 0 };
    painter.rect_filled(tab, radius, color);
    let [r, g, b, _] = color.to_srgba_unmultiplied();
    let luma = (0.2126 * r as f32 + 0.7152 * g as f32 + 0.0722 * b as f32) / 255.0;
    let icon_color = if luma > 0.52 {
        Color32::from_rgb(0x11, 0x13, 0x17)
    } else {
        Color32::WHITE
    };
    icon(painter, tab.center(), kind, icon_color);
    let (width, edge) = if current { (2.0, color) } else { (1.0, color.gamma_multiply(0.6)) };
    painter.rect_stroke(rect, Radius::SM, Stroke::new(width, edge), StrokeKind::Inside);

    let pos = pos2(tab.right() + 6.0, rect.center().y - name.size().y / 2.0);
    painter.galley(pos, name, text);
}

/// Small vector icons, independent of the font's glyph coverage.
fn icon(painter: &Painter, c: Pos2, kind: RefKind, color: Color32) {
    let s = Stroke::new(1.2, color);
    let p = |x: f32, y: f32| c + vec2(x, y);
    match kind {
        RefKind::Head | RefKind::LocalBranch => {
            painter.line_segment([p(-2.5, -3.0), p(-2.5, 3.0)], s);
            painter.line_segment([p(2.5, -3.0), p(2.5, -1.0)], s);
            painter.line_segment([p(2.5, -1.0), p(-2.5, 2.0)], s);
            for at in [p(-2.5, -4.0), p(-2.5, 4.0), p(2.5, -4.0)] {
                painter.circle_filled(at, 1.7, color);
            }
        }
        RefKind::RemoteBranch => {
            painter.circle_stroke(c, 4.5, s);
            painter.line_segment([p(-4.5, 0.0), p(4.5, 0.0)], s);
            painter.add(Shape::ellipse_stroke(c, vec2(2.0, 4.5), s));
        }
        RefKind::Tag => {
            painter.add(Shape::closed_line(
                vec![p(-4.5, -4.5), p(0.0, -4.5), p(4.5, 0.0), p(0.0, 4.5), p(-4.5, 0.0)],
                s,
            ));
            painter.circle_filled(p(-2.0, -2.0), 1.1, color);
        }
        RefKind::Stash => {
            let b = Rect::from_center_size(c, vec2(9.0, 8.0));
            painter.rect_stroke(b, 1.0, s, StrokeKind::Middle);
            painter.line_segment([p(-4.5, -1.0), p(4.5, -1.0)], s);
        }
    }
}

fn ref_title(r: &GitRef) -> String {
    let what = match r.kind {
        RefKind::Head => "Current branch",
        RefKind::LocalBranch => "Branch",
        RefKind::RemoteBranch => "Remote branch",
        RefKind::Tag => "Tag",
        RefKind::Stash => "Stash",
    };
    format!("{what}: {}", r.name)
}

fn faded(c: Color32) -> Color32 {
    c.gamma_multiply(0.35)
}

fn short(hash: &str) -> &str {
    hash.get(..8).unwrap_or(hash)
}

/// `needle` must be non-empty and lowercase. Allocation free for ASCII needles.
fn contains_ci(haystack: &str, needle: &str) -> bool {
    if needle.is_ascii() {
        let n = needle.as_bytes();
        haystack.as_bytes().windows(n.len()).any(|w| w.eq_ignore_ascii_case(n))
    } else {
        haystack.to_lowercase().contains(needle)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Context, Event, PointerButton, RawInput};

    fn history(n: usize) -> Vec<Commit> {
        (0..n)
            .map(|i| Commit {
                hash: format!("{i:040x}"),
                parents: vec![format!("{:040x}", i + 1)],
                author: "Ann".into(),
                email: "ann@example.com".into(),
                timestamp: 0,
                date: "8 Dec 2026 17:02".into(),
                refs: if i == 1 {
                    vec![GitRef { name: "topic".into(), kind: RefKind::LocalBranch }]
                } else {
                    Vec::new()
                },
                subject: format!("Commit number {i}"),
            })
            .collect()
    }

    fn frame(ctx: &Context, view: &mut GraphView, events: Vec<Event>) -> Option<GraphAction> {
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1000.0, 600.0))),
            events,
            ..Default::default()
        };
        let mut action = None;
        let mut avatars = AvatarCache::default();
        let signatures = HashMap::new();
        let mut out = ctx.run_ui(input, |ui| {
            action = view.show(ui, &mut avatars, &signatures).or(action.take());
        });
        out.textures_delta.clear();
        action
    }

    fn click_with(
        ctx: &Context,
        view: &mut GraphView,
        pos: Pos2,
        button: PointerButton,
    ) -> Option<GraphAction> {
        let press = |pressed| Event::PointerButton {
            pos,
            button,
            pressed,
            modifiers: Modifiers::NONE,
        };
        frame(ctx, view, vec![Event::PointerMoved(pos)]);
        frame(ctx, view, vec![press(true)]);
        frame(ctx, view, vec![press(false)])
    }

    fn click(ctx: &Context, view: &mut GraphView, pos: Pos2) -> Option<GraphAction> {
        click_with(ctx, view, pos, PointerButton::Primary)
    }

    fn key(key: Key) -> Vec<Event> {
        vec![Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }]
    }

    /// Screen position of a row (unscrolled).
    fn row_pos(row: usize, x: f32) -> Pos2 {
        let m = crate::theme::DensityMetrics::for_density(crate::settings_db::Density::default());
        pos2(x, m.graph_header_h + row as f32 * m.graph_row_h + m.graph_row_h / 2.0)
    }

    fn hash(i: usize) -> String {
        format!("{i:040x}")
    }

    #[test]
    fn click_and_keyboard_select() {
        let ctx = Context::default();
        let mut view = GraphView::default();
        view.set_data(history(100), &hash(0), 3);
        frame(&ctx, &mut view, Vec::new());

        let a = click(&ctx, &mut view, row_pos(0, 400.0));
        assert!(matches!(a, Some(GraphAction::SelectUncommitted)), "{a:?}");
        let a = frame(&ctx, &mut view, key(Key::ArrowDown));
        assert!(matches!(&a, Some(GraphAction::SelectCommit(h)) if *h == hash(0)), "{a:?}");
        let a = frame(&ctx, &mut view, key(Key::End));
        assert!(matches!(&a, Some(GraphAction::SelectCommit(h)) if *h == hash(99)), "{a:?}");
        frame(&ctx, &mut view, Vec::new());
        assert!(view.scroll_offset > 1000.0);
    }

    #[test]
    fn right_click_opens_menu_without_selecting() {
        let ctx = Context::default();
        let mut view = GraphView::default();
        view.set_data(history(5), "", 0);
        frame(&ctx, &mut view, Vec::new());
        let a = click_with(&ctx, &mut view, row_pos(2, 400.0), PointerButton::Secondary);
        assert!(a.is_none(), "{a:?}");
        frame(&ctx, &mut view, Vec::new());
        assert_eq!(view.menu.as_ref().and_then(|m| m.hash.clone()), Some(hash(2)));
        assert!(ctx.any_popup_open());
        assert_eq!(view.selected_row, None);
    }

    #[test]
    fn double_click_badge_checks_out() {
        let ctx = Context::default();
        let mut view = GraphView::default();
        view.set_data(history(5), "", 0);
        frame(&ctx, &mut view, Vec::new());
        // The badge of the second commit starts right after the graph column.
        let pos = row_pos(1, view.columns(0.0, 990.0).x[1] + CELL_PAD + 5.0);
        click(&ctx, &mut view, pos);
        let a = click(&ctx, &mut view, pos);
        assert!(matches!(&a, Some(GraphAction::Checkout(n)) if n == "topic"), "{a:?}");
    }

    #[test]
    fn right_click_targets_badge_and_uncommitted_row() {
        let ctx = Context::default();
        let mut view = GraphView::default();
        view.set_data(history(5), "", 1);
        frame(&ctx, &mut view, Vec::new());
        let x = view.columns(0.0, 990.0).x[1] + CELL_PAD + 5.0;
        click_with(&ctx, &mut view, row_pos(2, x), PointerButton::Secondary);
        let badge = view.menu.as_ref().and_then(|m| m.badge.clone());
        assert_eq!(badge.map(|b| b.name), Some("topic".into()));

        let mut view = GraphView::default();
        let ctx = Context::default();
        view.set_data(history(5), "", 1);
        frame(&ctx, &mut view, Vec::new());
        click_with(&ctx, &mut view, row_pos(0, 400.0), PointerButton::Secondary);
        frame(&ctx, &mut view, Vec::new());
        assert!(view.menu.as_ref().is_some_and(|m| m.hash.is_none()));
        assert!(ctx.any_popup_open());
    }

    #[test]
    fn remote_is_combined_with_matching_local() {
        let r = |name: &str, kind| GitRef { name: name.into(), kind };
        let refs = [
            r("feature/x", RefKind::Head),
            r("origin/feature/x", RefKind::RemoteBranch),
            r("origin/other", RefKind::RemoteBranch),
        ];
        assert_eq!(local_of(&refs, &refs[1]), Some(&refs[0]));
        assert_eq!(local_of(&refs, &refs[2]), None);
        assert_eq!(local_of(&refs, &refs[0]), None);
    }

    #[test]
    fn search_steps_and_wraps() {
        let mut view = GraphView::default();
        view.set_data(history(30), "", 0);
        assert_eq!(view.search_info(), (0, 0));
        view.set_search("number 1");
        // 1 and 10..19
        assert_eq!(view.search_info(), (1, 11));
        view.search_step(false);
        assert_eq!(view.search_info(), (11, 11));
        view.search_step(true);
        view.search_step(true);
        assert_eq!(view.search_info(), (2, 11));
        view.set_search("number 1");
        assert_eq!(view.search_info(), (2, 11));
        view.set_data(history(30), "", 2);
        assert_eq!(view.search_info(), (2, 11));
        view.set_search("nothing here");
        view.search_step(true);
        assert_eq!(view.search_info(), (0, 0));
    }

    #[test]
    fn load_more_once_per_data_set() {
        let ctx = Context::default();
        let mut view = GraphView::default();
        view.set_data(history(10), "", 0);
        assert!(matches!(frame(&ctx, &mut view, Vec::new()), Some(GraphAction::LoadMore)));
        assert!(frame(&ctx, &mut view, Vec::new()).is_none());
        // Same window again: no loop. Bigger window: ask again.
        view.set_data(history(10), "", 0);
        assert!(frame(&ctx, &mut view, Vec::new()).is_none());
        view.set_data(history(20), "", 0);
        assert!(matches!(frame(&ctx, &mut view, Vec::new()), Some(GraphAction::LoadMore)));
        // Complete history never asks.
        let mut full = history(5);
        full[4].parents.clear();
        view.set_data(full, "", 0);
        assert!(frame(&ctx, &mut view, Vec::new()).is_none());
    }

    #[test]
    fn search_and_refresh_keep_position() {
        let ctx = Context::default();
        let mut view = GraphView::default();
        view.set_data(history(1000), "", 0);
        frame(&ctx, &mut view, Vec::new());
        view.set_search("NUMBER 500");
        assert_eq!(view.matches.iter().filter(|&&m| m).count(), 1);
        frame(&ctx, &mut view, Vec::new());
        let before = view.scroll_offset;
        let r = crate::theme::DensityMetrics::for_density(crate::settings_db::Density::default()).graph_row_h;
        assert!(before > 400.0 * r);

        view.select(501);
        // Two new commits appear on top.
        let mut newer = history(1000);
        for k in 0..2 {
            let mut c = newer[0].clone();
            c.hash = format!("new{k}");
            c.parents = vec![newer[0].hash.clone()];
            newer.insert(0, c);
        }
        view.set_data(newer, "", 0);
        frame(&ctx, &mut view, Vec::new());
        assert!((view.scroll_offset - before - 2.0 * r).abs() < 1.0);
        assert_eq!(view.selected_row, Some(503));
        view.clear_selection();
        assert_eq!(view.selected_row, None);
    }

    #[test]
    fn narrow_and_empty_do_not_panic() {
        let ctx = Context::default();
        let mut view = GraphView::default();
        frame(&ctx, &mut view, Vec::new());
        view.set_data(history(3), "", 2);
        for w in [0.0, 40.0, 200.0] {
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(w, 40.0))),
                ..Default::default()
            };
            let mut avatars = AvatarCache::default();
            let signatures = HashMap::new();
            let mut out = ctx.run_ui(input, |ui| {
                view.show(ui, &mut avatars, &signatures);
            });
            out.textures_delta.clear();
        }
    }
}
