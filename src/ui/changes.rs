//! The change lists of Source Control: Merge / Staged / Changes sections, tree or flat,
//! with multi selection. Rows are flattened once per change and then virtualized.
use crate::ui::widgets::Pointer as _;
use crate::theme::{Radius, Space, TextSize};
use crate::app::App;
use crate::git::StashOptions;
use crate::launcher::Tool;
use crate::model::{ChangeKind, FileChange, RepoStatus};
use crate::theme::Palette;
use crate::ui::dialogs::Dialog;
use crate::ui::fonts::semibold;
use crate::ui::jobs::Op;
use crate::ui::nav::OverlayKind;
use crate::ui::widgets::{self, Icon};
use egui::{Align2, FontId, Key, Modifiers, Rect, Sense, Stroke, pos2, vec2};
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

const INDENT: f32 = 12.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Section {
    Merge,
    Staged,
    Changes,
}

const SECTIONS: [Section; 3] = [Section::Merge, Section::Staged, Section::Changes];

impl Section {
    fn title(self) -> &'static str {
        match self {
            Section::Merge => "Merge Changes",
            Section::Staged => "Staged Changes",
            Section::Changes => "Changes",
        }
    }
}

#[derive(Debug)]
enum RowKind {
    Header,
    /// Full directory path, the (possibly compacted) label and every file below.
    Folder { dir: String, label: String, files: Vec<usize>, open: bool },
    File(usize),
}

#[derive(Debug)]
struct Row {
    section: Section,
    depth: usize,
    kind: RowKind,
}

#[derive(Default)]
pub struct Changes {
    /// Status revision, layout, and filter the rows were built from.
    built: Option<(u64, bool, String)>,
    pub filter: String,
    pub filter_open: bool,
    pub focus_filter: bool,
    files: [Vec<FileChange>; 3],
    rows: Vec<Row>,
    collapsed: HashSet<Section>,
    folded: HashSet<(Section, String)>,
    selected: HashSet<(Section, String)>,
    /// Start of a Shift range.
    anchor: Option<(Section, String)>,
    /// The last click was in the list, so Space belongs to it.
    active: bool,
    drag: Option<(Section, Vec<FileChange>)>,
}

/// Paths git needs to (un)stage a change; renames involve both sides.
fn paths(changes: &[FileChange]) -> Vec<String> {
    let mut paths = Vec::new();
    for change in changes {
        paths.push(change.path.clone());
        if change.kind == ChangeKind::Renamed {
            paths.extend(change.old_path.clone());
        }
    }
    paths
}

/// Folders first, then files, both by name. Chains of single folders become one node.
fn tree(
    rows: &mut Vec<Row>,
    folded: &HashSet<(Section, String)>,
    section: Section,
    files: &[FileChange],
    members: &[usize],
    prefix: usize,
    depth: usize,
) {
    let mut folders: BTreeMap<(String, &str), Vec<usize>> = BTreeMap::new();
    let mut leaves: Vec<(String, usize)> = Vec::new();
    for &i in members {
        let rest = &files[i].path.trim_end_matches('/')[prefix..];
        match rest.split_once('/') {
            Some((folder, _)) => {
                folders.entry((folder.to_lowercase(), folder)).or_default().push(i)
            }
            None => leaves.push((rest.to_lowercase(), i)),
        }
    }
    for ((_, name), below) in folders {
        let mut end = prefix + name.len();
        // Compact while everything below sits in one single subfolder.
        loop {
            let mut next = None;
            let single = below.iter().all(|&i| {
                let path = files[i].path.trim_end_matches('/');
                match path[end + 1..].split_once('/') {
                    Some((folder, _)) => *next.get_or_insert(folder) == folder,
                    None => false,
                }
            });
            match next {
                Some(folder) if single => end += 1 + folder.len(),
                _ => break,
            }
        }
        let dir = files[below[0]].path[..end].to_owned();
        let open = !folded.contains(&(section, dir.clone()));
        let label = dir[prefix..].replace('/', "\\");
        let kind = RowKind::Folder { dir, label, files: below.clone(), open };
        rows.push(Row { section, depth, kind });
        if open {
            tree(rows, folded, section, files, &below, end + 1, depth + 1);
        }
    }
    leaves.sort();
    rows.extend(leaves.into_iter().map(|(_, i)| Row { section, depth, kind: RowKind::File(i) }));
}

impl Changes {
    fn list(&self, section: Section) -> &[FileChange] {
        &self.files[section as usize]
    }

    fn sync(&mut self, status: &RepoStatus, staged: &[FileChange], revision: u64, flat: bool) {
        if self.built.as_ref().is_some_and(|(r, f, q)| *r == revision && *f == flat && *q == self.filter) {
            return;
        }
        let conflicted = |c: &&FileChange| c.kind == ChangeKind::Conflicted;
        self.files = [
            status.unstaged.iter().filter(conflicted).cloned().collect(),
            staged.to_vec(),
            status.unstaged.iter().filter(|c| !conflicted(c)).cloned().collect(),
        ];
        // Selected files stay selected when they move between the sections.
        let exists = |section: Section, path: &str| {
            self.files[section as usize].iter().any(|c| c.path == path)
        };
        self.selected = self
            .selected
            .drain()
            .filter_map(|(section, path)| {
                let now = std::iter::once(section)
                    .chain(SECTIONS)
                    .find(|&s| exists(s, &path))?;
                Some((now, path))
            })
            .collect();
        self.layout(flat);
        self.built = Some((revision, flat, self.filter.clone()));
    }

    fn layout(&mut self, flat: bool) {
        let needle = self.filter.trim().to_lowercase();
        let mut rows = Vec::new();
        for section in SECTIONS {
            let files = &self.files[section as usize];
            if section == Section::Merge && files.is_empty() {
                continue;
            }
            rows.push(Row { section, depth: 0, kind: RowKind::Header });
            if self.collapsed.contains(&section) {
                continue;
            }
            let matching: Vec<usize> = (0..files.len())
                .filter(|&i| {
                    needle.is_empty()
                        || files[i].path.to_lowercase().contains(&needle)
                        || files[i]
                            .old_path
                            .as_ref()
                            .is_some_and(|o| o.to_lowercase().contains(&needle))
                })
                .collect();
            if flat {
                rows.extend(
                    matching.into_iter().map(|i| Row { section, depth: 0, kind: RowKind::File(i) }),
                );
            } else {
                tree(&mut rows, &self.folded, section, files, &matching, 0, 0);
            }
        }
        self.rows = rows;
    }

    fn is_selected(&self, section: Section, path: &str) -> bool {
        self.selected.iter().any(|(s, p)| *s == section && p == path)
    }

    /// Selected files of the given sections, in list order.
    fn selection(&self, sections: &[Section]) -> Vec<FileChange> {
        sections
            .iter()
            .flat_map(|&s| self.list(s).iter().filter(move |c| self.is_selected(s, &c.path)))
            .cloned()
            .collect()
    }

    /// A button on a selected row acts on the whole selection.
    fn targets(&self, section: Section, index: usize) -> Vec<FileChange> {
        let file = &self.list(section)[index];
        if !self.is_selected(section, &file.path) {
            return vec![file.clone()];
        }
        match section {
            Section::Staged => self.selection(&[Section::Staged]),
            _ => self.selection(&[Section::Merge, Section::Changes]),
        }
    }

    /// Returns whether the diff should open (plain click).
    fn click(&mut self, row: usize, modifiers: Modifiers) -> bool {
        let key = |r: &Row, files: &[Vec<FileChange>; 3]| match r.kind {
            RowKind::File(i) => Some((r.section, files[r.section as usize][i].path.clone())),
            _ => None,
        };
        let Some(clicked) = self.rows.get(row).and_then(|r| key(r, &self.files)) else {
            return false;
        };
        if modifiers.shift {
            let from = self
                .anchor
                .as_ref()
                .and_then(|a| self.rows.iter().position(|r| key(r, &self.files).as_ref() == Some(a)))
                .unwrap_or(row);
            if !modifiers.command {
                self.selected.clear();
            }
            let range = from.min(row)..=from.max(row);
            let keys: Vec<_> =
                self.rows[range].iter().filter_map(|r| key(r, &self.files)).collect();
            self.selected.extend(keys);
            false
        } else if modifiers.command {
            if !self.selected.remove(&clicked) {
                self.selected.insert(clicked.clone());
            }
            self.anchor = Some(clicked);
            false
        } else {
            self.selected.clear();
            self.selected.insert(clicked.clone());
            self.anchor = Some(clicked);
            true
        }
    }
}

enum Action {
    Open(FileChange, bool),
    OpenInNewTab(FileChange, bool),
    OpenFile(String),
    OpenInTool(Tool, String),
    Reveal(String),
    Stage(Vec<FileChange>),
    Unstage(Vec<FileChange>),
    Discard(Vec<FileChange>),
    /// Stash these files right away.
    Stash(Vec<FileChange>),
    /// Open the stash dialog with these files checked.
    StashDialog(Vec<FileChange>),
    AddToGitignore(Vec<String>),
    PurgeAndIgnore(Vec<String>),
    StageAll,
    UnstageAll,
    History(String),
    Blame(String),
    Toggle(Section, Option<String>),
}

/// "Stash" (right away) and "Stash…" (dialog) for the given files.
fn stash_items(ui: &mut egui::Ui, writable: bool, files: &[FileChange], action: &mut Option<Action>) {
    let enabled = writable && !files.is_empty();
    let many = if files.len() > 1 { format!(" {} files", files.len()) } else { String::new() };
    if ui.add_enabled(enabled, egui::Button::new(format!("Stash{many}"))).clicked() {
        *action = Some(Action::Stash(files.to_vec()));
        ui.close();
    }
    if ui.add_enabled(enabled, egui::Button::new(format!("Stash{many}…"))).clicked() {
        *action = Some(Action::StashDialog(files.to_vec()));
        ui.close();
    }
}

fn full_path_string(repo: &Path, rel: &str) -> String {
    let joined = repo.join(rel);
    std::path::absolute(&joined)
        .unwrap_or(joined)
        .to_string_lossy()
        .into_owned()
}

fn extension_patterns(targets: &[FileChange]) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for c in targets {
        if c.path == ".gitignore" {
            continue;
        }
        if let Some(ext) = Path::new(&c.path).extension().and_then(|e| e.to_str())
            && !ext.is_empty()
        {
            let pat = format!("*.{ext}");
            if seen.insert(pat.clone()) {
                out.push(pat);
            }
        }
    }
    out
}

fn open_in_editor_menu(
    ui: &mut egui::Ui,
    editors: &[Tool],
    enabled: bool,
    rel: &str,
    action: &mut Option<Action>,
) {
    match editors {
        [] => {}
        [ed] => {
            if ui
                .add_enabled(enabled, egui::Button::new(format!("Open in {}", ed.label())))
                .clicked()
            {
                *action = Some(Action::OpenInTool(*ed, rel.to_owned()));
                ui.close();
            }
        }
        many => {
            ui.add_enabled_ui(enabled, |ui| {
                ui.menu_button("Open in Editor", |ui| {
                    for &ed in many {
                        if ui.button(ed.label()).clicked() {
                            *action = Some(Action::OpenInTool(ed, rel.to_owned()));
                            ui.close();
                        }
                    }
                });
            });
        }
    }
}

fn chevron(ui: &egui::Ui, center: egui::Pos2, open: bool) {
    let p = Palette::of(ui);
    let rect = Rect::from_center_size(center, vec2(12.0, 12.0));
    let icon = if open { Icon::ChevronDown } else { Icon::ChevronRight };
    widgets::paint_icon(ui.painter(), rect, icon, p.text_dim);
}

/// Button slot counted from the right edge of a row; slot 0 is left of the status letter.
fn slot(rect: Rect, slot: f32) -> Rect {
    Rect::from_center_size(pos2(rect.right() - 34.0 - slot * 23.0, rect.center().y), vec2(22.0, 22.0))
}

/// Icon button that works even though the whole row is clickable.
fn button(ui: &mut egui::Ui, rect: Rect, id: egui::Id, icon: Icon, tip: &str, on: bool) -> bool {
    ui.add_enabled_ui(on, |ui| widgets::icon_button_at(ui, rect, id, icon, tip).clicked())
        .inner
}

impl App {
    /// The sections of the selected repository.
    pub(crate) fn changes_ui(&mut self, ui: &mut egui::Ui, repo: &PathBuf) {
        let Some(state) = self.repos.get(repo) else {
            return;
        };
        let Some(status) = &state.status else { return };
        let writable = state.allows(&Op::StageAll);
        let flat = self.config.flat_changes;
        if self.view.changes.filter_open {
            let filter_id = egui::Id::unique("changes-filter");
            let has_q = !self.view.changes.filter.is_empty();
            let row_w = ui.available_width();
            ui.allocate_ui_with_layout(
                vec2(row_w, 28.0),
                egui::Layout::right_to_left(egui::Align::Center),
                |ui| {
                    let close_tip = if has_q { "Clear filter" } else { "Hide filter" };
                    if widgets::icon_button(ui, Icon::Close, close_tip).clicked() {
                        if has_q {
                            self.view.changes.filter.clear();
                            self.view.changes.focus_filter = true;
                        } else {
                            self.view.changes.filter_open = false;
                        }
                    }
                    let resp = ui.add(
                        egui::TextEdit::singleline(&mut self.view.changes.filter)
                            .id(filter_id)
                            .hint_text("Filter changed files…")
                            .desired_width(f32::INFINITY)
                            .clip_text(true)
                            .margin(egui::Margin::symmetric(8, 5)),
                    );
                    if std::mem::take(&mut self.view.changes.focus_filter) {
                        resp.request_focus();
                    }
                    widgets::active_filter_border(ui, &resp, has_q);
                },
            );
            ui.add_space(Space::XS);
        }
        let staged = state.effective_staged(status);
        let editors: Vec<Tool> = self.tools.iter().copied().filter(|t| t.is_editor()).collect();
        let list = &mut self.view.changes;
        list.sync(status, staged, state.revision, flat);

        let p = Palette::of(ui);
        let open = match self.active_overlay_kind() {
            Some(OverlayKind::Working { path, staged, .. }) => Some((path.clone(), *staged)),
            _ => None,
        };
        let list = &self.view.changes;
        let active_drag = list.drag.clone();
        let mut start_drag: Option<(Section, Vec<FileChange>)> = None;
        let mut drop_target: Option<Section> = None;
        let mut action = None;
        let mut clicked = None;
        let area = ui.available_rect_before_wrap();
        let clean = list.files.iter().all(Vec::is_empty);

        let row_h = crate::theme::metrics(ui).file_row_h;
        ui.spacing_mut().item_spacing.y = 0.0;
        egui::ScrollArea::vertical()
            .id_salt("changes")
            .auto_shrink([false, false])
            .show_rows(ui, row_h, list.rows.len(), |ui, range| {
                for index in range {
                    let row = &list.rows[index];
                    let section = row.section;
                    let (rect, response) =
                        ui.allocate_exact_size(vec2(ui.available_width(), row_h), Sense::click_and_drag());
                    let response = response.pointer();
                    let hovered = ui.rect_contains_pointer(rect);
                    if let Some((src_sec, _)) = &active_drag {
                        let valid_drop = (*src_sec == Section::Changes && section == Section::Staged)
                            || (*src_sec == Section::Staged && section == Section::Changes);
                        if valid_drop && hovered {
                            drop_target = Some(section);
                            ui.painter().rect_stroke(
                                rect,
                                Radius::SM,
                                Stroke::new(1.5, p.accent),
                                egui::StrokeKind::Inside,
                            );
                        }
                    }
                    let y = rect.center().y;
                    let indent = rect.left() + 4.0 + row.depth as f32 * INDENT;
                    let id = ui.scope_id().with(("change", section, index));
                    match &row.kind {
                        RowKind::Header => {
                            let files = list.list(section);
                            if hovered {
                                ui.painter().rect_filled(rect, Radius::MD, p.hover);
                            }
                            chevron(ui, pos2(indent + 6.0, y), !list.collapsed.contains(&section));
                            let color =
                                if section == Section::Merge { p.conflict } else { p.text };
                            let drawn = ui.painter().text(
                                pos2(indent + 16.0, y),
                                Align2::LEFT_CENTER,
                                section.title(),
                                semibold(TextSize::SM),
                                color,
                            );
                            let count = files.len().to_string();
                            widgets::badge(
                                ui.painter(),
                                drawn.right() + 14.0 + 7.0 * count.len() as f32,
                                y,
                                &count,
                                p.border,
                                p.text_dim,
                            );
                            let right = |n: f32| {
                                Rect::from_center_size(
                                    pos2(rect.right() - 12.0 - n * 24.0, y),
                                    vec2(22.0, 22.0),
                                )
                            };
                            let on = writable && !files.is_empty();
                            match section {
                                Section::Merge => {
                                    let tip = "Stage all (mark as resolved)";
                                    if button(ui, right(0.0), id, Icon::Plus, tip, on) {
                                        action = Some(Action::Stage(files.to_vec()));
                                    }
                                }
                                Section::Staged => {
                                    if button(ui, right(0.0), id, Icon::Minus, "Unstage all", on) {
                                        action = Some(Action::UnstageAll);
                                    }
                                }
                                Section::Changes => {
                                    if button(ui, right(0.0), id, Icon::Plus, "Stage all", on) {
                                        action = Some(Action::StageAll);
                                    }
                                    let discard = id.with("discard");
                                    let tip = "Discard all changes";
                                    if button(ui, right(1.0), discard, Icon::Discard, tip, on) {
                                        action = Some(Action::Discard(files.to_vec()));
                                    }
                                }
                            }
                            if response.clicked() {
                                action = Some(Action::Toggle(section, None));
                            }
                        }
                        RowKind::Folder { dir, label, files, open } => {
                            if hovered {
                                ui.painter().rect_filled(rect, Radius::MD, p.hover);
                            }
                            chevron(ui, pos2(indent + 6.0, y), *open);
                            let icon =
                                Rect::from_center_size(pos2(indent + 21.0, y), vec2(16.0, 16.0));
                            widgets::paint_icon(ui.painter(), icon, Icon::Folder, p.text_dim);
                            widgets::text_line(
                                ui.painter(),
                                pos2(indent + 32.0, y),
                                rect.right() - indent - 32.0 - 70.0,
                                &[(label, FontId::proportional(TextSize::MD), p.text)],
                            );
                            let below = || -> Vec<FileChange> {
                                files.iter().map(|&i| list.list(section)[i].clone()).collect()
                            };
                            let staged = section == Section::Staged;
                            let (icon, tip) = if staged {
                                (Icon::Minus, "Unstage folder")
                            } else {
                                (Icon::Plus, "Stage folder")
                            };
                            if button(ui, slot(rect, 0.0), id, icon, tip, writable) {
                                action = Some(if staged {
                                    Action::Unstage(below())
                                } else {
                                    Action::Stage(below())
                                });
                            }
                            let discardable = section == Section::Changes;
                            if hovered && discardable {
                                let tip = "Discard changes in folder";
                                let id = id.with("discard");
                                if button(ui, slot(rect, 1.0), id, Icon::Discard, tip, writable) {
                                    action = Some(Action::Discard(below()));
                                }
                            }
                            if response.clicked() {
                                action = Some(Action::Toggle(section, Some(dir.clone())));
                            }
                            response.context_menu(|ui| {
                                if ui.add_enabled(writable, egui::Button::new(tip)).clicked() {
                                    action = Some(if staged {
                                        Action::Unstage(below())
                                    } else {
                                        Action::Stage(below())
                                    });
                                    ui.close();
                                }
                                if discardable
                                    && ui
                                        .add_enabled(writable, egui::Button::new("Discard folder…"))
                                        .clicked()
                                {
                                    action = Some(Action::Discard(below()));
                                    ui.close();
                                }
                                let stashable: Vec<FileChange> = below()
                                    .into_iter()
                                    .filter(|c| c.kind != ChangeKind::Conflicted)
                                    .collect();
                                stash_items(ui, writable, &stashable, &mut action);
                                if ui
                                    .add_enabled(
                                        writable,
                                        egui::Button::new("Add folder to .gitignore"),
                                    )
                                    .clicked()
                                {
                                    let pattern = format!(
                                        "{}/",
                                        dir.replace('\\', "/").trim_end_matches('/')
                                    );
                                    action = Some(Action::AddToGitignore(vec![pattern]));
                                    ui.close();
                                }
                                if ui
                                    .add_enabled(
                                        writable,
                                        egui::Button::new(
                                            "Delete folder from Git, disk & history + .gitignore…",
                                        ),
                                    )
                                    .clicked()
                                {
                                    let pattern = format!(
                                        "{}/",
                                        dir.replace('\\', "/").trim_end_matches('/')
                                    );
                                    action = Some(Action::PurgeAndIgnore(vec![pattern]));
                                    ui.close();
                                }
                                if ui.button("Copy path").clicked() {
                                    ui.ctx().copy_text(dir.clone());
                                    ui.close();
                                }
                                if ui.button("Copy full path").clicked() {
                                    ui.ctx().copy_text(full_path_string(repo, dir));
                                    ui.close();
                                }
                                if ui.button("Reveal in File Explorer").clicked() {
                                    action = Some(Action::Reveal(dir.clone()));
                                    ui.close();
                                }
                                open_in_editor_menu(ui, &editors, true, dir, &mut action);
                            });
                        }
                        RowKind::File(i) => {
                            let change = &list.list(section)[*i];
                            let staged = section == Section::Staged;
                            let selected = list.is_selected(section, &change.path);
                            let shown = open
                                .as_ref()
                                .is_some_and(|(path, s)| *s == staged && *path == change.path);
                            if selected || shown {
                                ui.painter().rect_filled(rect, Radius::MD, p.selected);
                            } else if hovered {
                                ui.painter().rect_filled(rect, Radius::MD, p.hover);
                            }

                            let (dir, name) = widgets::split_path(&change.path);
                            ui.painter().text(
                                pos2(rect.right() - 11.0, y),
                                Align2::CENTER_CENTER,
                                change.kind.letter(),
                                semibold(TextSize::SM),
                                widgets::kind_color(&p, change.kind),
                            );
                            let discardable = section == Section::Changes;
                            let buttons = match (hovered, discardable) {
                                (false, _) => 1.0,
                                (true, false) => 2.0,
                                (true, true) => 3.0,
                            };
                            let deleted = change.kind == ChangeKind::Deleted;
                            let left = indent + if flat { 8.0 } else { 18.0 };
                            let width = rect.right() - left - 24.0 - buttons * 23.0;
                            let color = if deleted { p.text_dim } else { p.text };
                            let dir = if flat { dir } else { "" };
                            let galley = ui.painter().layout_job(widgets::elided(
                                width,
                                &[
                                    (name, FontId::proportional(TextSize::MD), color),
                                    ("  ", FontId::proportional(TextSize::SM), p.text_dim),
                                    (dir, FontId::proportional(TextSize::SM), p.text_dim),
                                ],
                            ));
                            let size = galley.size();
                            ui.painter().galley(pos2(left, y - size.y / 2.0), galley, p.text);
                            if deleted {
                                ui.painter().line_segment(
                                    [pos2(left, y), pos2(left + size.x.min(width), y)],
                                    Stroke::new(1.0, p.text_dim),
                                );
                            }

                            let (icon, tip) = if staged {
                                (Icon::Minus, "Unstage")
                            } else if section == Section::Merge {
                                (Icon::Plus, "Stage (mark as resolved)")
                            } else {
                                (Icon::Plus, "Stage")
                            };
                            let toggle = || {
                                let targets = list.targets(section, *i);
                                if staged {
                                    Action::Unstage(targets)
                                } else {
                                    Action::Stage(targets)
                                }
                            };
                            let exists = !deleted;
                            if button(ui, slot(rect, 0.0), id, icon, tip, writable) {
                                action = Some(toggle());
                            }
                            if hovered {
                                let mut next = 1.0;
                                if discardable {
                                    let id = id.with("discard");
                                    let spot = slot(rect, next);
                                    let tip = "Discard changes";
                                    if button(ui, spot, id, Icon::Discard, tip, writable) {
                                        action = Some(Action::Discard(list.targets(section, *i)));
                                    }
                                    next += 1.0;
                                }
                                let id = id.with("file");
                                let spot = slot(rect, next);
                                if button(ui, spot, id, Icon::GoToFile, "Open file", exists) {
                                    action = Some(Action::OpenFile(change.path.clone()));
                                }
                            }
                            if response.middle_clicked() || response.double_clicked() {
                                action = Some(Action::OpenInNewTab(change.clone(), staged));
                            } else if response.clicked() {
                                clicked = Some((index, ui.input(|i| i.modifiers)));
                            }
                            if response.drag_started() && writable {
                                start_drag = Some((section, list.targets(section, *i)));
                            }
                            if response.secondary_clicked() && !selected {
                                clicked = Some((index, Modifiers::NONE));
                            }
                            let tip_path = match &change.old_path {
                                Some(old) => format!("{old} → {}", change.path),
                                None => change.path.clone(),
                            };
                            let tip_full = if change.kind == ChangeKind::Conflicted {
                                tip_path
                            } else {
                                format!("{tip_path}\nMiddle-click to open in new tab")
                            };
                            response.on_hover_text(tip_full).context_menu(|ui| {
                                ui.set_min_width(190.0);
                                let n = list.targets(section, *i).len();
                                let many = if n > 1 { format!(" {n} files") } else { String::new() };
                                let conflicted = change.kind == ChangeKind::Conflicted;
                                let first = if conflicted {
                                    "Resolve conflicts"
                                } else {
                                    "Open changes"
                                };
                                if ui.button(first).clicked() {
                                    action = Some(Action::Open(change.clone(), staged));
                                    ui.close();
                                }
                                if !conflicted && ui.button("Open diff in new tab").clicked() {
                                    action = Some(Action::OpenInNewTab(change.clone(), staged));
                                    ui.close();
                                }
                                if ui.add_enabled(exists, egui::Button::new("Open file")).clicked()
                                {
                                    action = Some(Action::OpenFile(change.path.clone()));
                                    ui.close();
                                }
                                ui.separator();
                                let label = format!("{tip}{many}");
                                if ui.add_enabled(writable, egui::Button::new(label)).clicked() {
                                    action = Some(toggle());
                                    ui.close();
                                }
                                let label = format!("Discard{many}…");
                                if discardable
                                    && ui
                                        .add_enabled(writable, egui::Button::new(label))
                                        .clicked()
                                {
                                    action = Some(Action::Discard(list.targets(section, *i)));
                                    ui.close();
                                }
                                let targets = list.targets(section, *i);
                                let stashable: Vec<FileChange> = targets
                                    .iter()
                                    .filter(|c| c.kind != ChangeKind::Conflicted)
                                    .cloned()
                                    .collect();
                                stash_items(ui, writable, &stashable, &mut action);
                                let can_ignore =
                                    writable && targets.iter().any(|c| c.path != ".gitignore");
                                let ignore_label = if n > 1 {
                                    format!("Add {n} files to .gitignore")
                                } else {
                                    "Add to .gitignore".to_owned()
                                };
                                if ui
                                    .add_enabled(can_ignore, egui::Button::new(ignore_label))
                                    .clicked()
                                {
                                    action = Some(Action::AddToGitignore(paths(&targets)));
                                    ui.close();
                                }
                                let ext_patterns = extension_patterns(&targets);
                                if !ext_patterns.is_empty() {
                                    let ext_label = if ext_patterns.len() == 1 {
                                        format!("Ignore {} in .gitignore", ext_patterns[0])
                                    } else {
                                        format!(
                                            "Ignore {} extensions in .gitignore",
                                            ext_patterns.len()
                                        )
                                    };
                                    if ui
                                        .add_enabled(writable, egui::Button::new(ext_label))
                                        .clicked()
                                    {
                                        action = Some(Action::AddToGitignore(ext_patterns));
                                        ui.close();
                                    }
                                }
                                let purge_label = if n > 1 {
                                    format!(
                                        "Delete {n} files from Git, disk & history + .gitignore…"
                                    )
                                } else {
                                    "Delete from Git, disk & history + .gitignore…".to_owned()
                                };
                                if ui
                                    .add_enabled(can_ignore, egui::Button::new(purge_label))
                                    .clicked()
                                {
                                    let purge_paths: Vec<String> = targets
                                        .iter()
                                        .filter(|c| c.path != ".gitignore")
                                        .map(|c| c.path.clone())
                                        .collect();
                                    action = Some(Action::PurgeAndIgnore(purge_paths));
                                    ui.close();
                                }
                                ui.separator();
                                let tracked = change.kind != ChangeKind::Untracked;
                                // Before the rename is committed, history knows the old name.
                                let known = change.old_path.as_ref().unwrap_or(&change.path);
                                let history = egui::Button::new("File history");
                                if ui.add_enabled(tracked, history).clicked() {
                                    action = Some(Action::History(known.clone()));
                                    ui.close();
                                }
                                let blame = egui::Button::new("Blame");
                                if ui.add_enabled(tracked && exists, blame).clicked() {
                                    action = Some(Action::Blame(change.path.clone()));
                                    ui.close();
                                }
                                ui.separator();
                                if ui.button("Copy path").clicked() {
                                    ui.ctx().copy_text(change.path.clone());
                                    ui.close();
                                }
                                if ui.button("Copy full path").clicked() {
                                    ui.ctx().copy_text(full_path_string(repo, &change.path));
                                    ui.close();
                                }
                                if ui.button("Reveal in File Explorer").clicked() {
                                    action = Some(Action::Reveal(change.path.clone()));
                                    ui.close();
                                }
                                open_in_editor_menu(
                                    ui,
                                    &editors,
                                    exists,
                                    &change.path,
                                    &mut action,
                                );
                            });
                        }
                    }
                }
                if clean {
                    ui.add_space(Space::MD);
                    ui.vertical_centered(|ui| {
                        ui.colored_label(p.text_dim, "The working tree is clean.")
                    });
                }
            });

        if let Some(drag) = start_drag {
            self.view.changes.drag = Some(drag);
        }
        if let Some((src_sec, files)) = &self.view.changes.drag {
            if let Some(pos) = ui.ctx().pointer_latest_pos() {
                let verb = if *src_sec == Section::Changes { "Stage" } else { "Unstage" };
                let label = if files.len() == 1 {
                    format!("{verb} {}", widgets::split_path(&files[0].path).1)
                } else {
                    format!("{verb} {} files", files.len())
                };
                egui::Area::new(ui.scope_id().with("changes-drag-pill"))
                    .order(egui::Order::Tooltip)
                    .fixed_pos(pos + vec2(12.0, 12.0))
                    .interactable(false)
                    .show(ui.ctx(), |ui| {
                        egui::Frame::popup(ui.style()).show(ui, |ui| {
                            ui.label(egui::RichText::new(label).small().color(p.text));
                        });
                    });
            }
            if ui.input(|i| i.pointer.any_released()) {
                if let Some(target_sec) = drop_target {
                    let files = files.clone();
                    if target_sec == Section::Staged {
                        action = Some(Action::Stage(files));
                    } else if target_sec == Section::Changes {
                        action = Some(Action::Unstage(files));
                    }
                }
                self.view.changes.drag = None;
            }
        }

        // Space (un)stages the selection while the list was the last thing clicked.
        let pressed = ui.input(|i| i.pointer.any_pressed().then(|| i.pointer.interact_pos()));
        if let Some(pos) = pressed.flatten()
            && !egui::Popup::is_any_open(ui.ctx())
        {
            self.view.changes.active = area.contains(pos);
        }
        let keys = self.view.changes.active
            && writable
            && self.dialog.is_none()
            && self.switcher.is_none()
            && !ui.ctx().text_edit_focused();
        if self.view.changes.active
            && self.dialog.is_none()
            && self.switcher.is_none()
            && self.settings_modal.is_none()
            && self.command_palette.is_none()
            && !ui.ctx().text_edit_focused()
            && !egui::Popup::is_any_open(ui.ctx())
        {
            let step = ui.input_mut(|i| {
                if i.consume_key(Modifiers::NONE, Key::J) || i.consume_key(Modifiers::NONE, Key::ArrowDown) {
                    Some(1isize)
                } else if i.consume_key(Modifiers::NONE, Key::K) || i.consume_key(Modifiers::NONE, Key::ArrowUp) {
                    Some(-1isize)
                } else {
                    None
                }
            });
            if let Some(delta) = step {
                let file_indices: Vec<usize> = self
                    .view
                    .changes
                    .rows
                    .iter()
                    .enumerate()
                    .filter_map(|(idx, r)| matches!(r.kind, RowKind::File(_)).then_some(idx))
                    .collect();
                if !file_indices.is_empty() {
                    let cur_pos = file_indices
                        .iter()
                        .position(|&idx| {
                            let r = &self.view.changes.rows[idx];
                            if let RowKind::File(fi) = r.kind {
                                self.view.changes.is_selected(r.section, &self.view.changes.list(r.section)[fi].path)
                            } else {
                                false
                            }
                        })
                        .unwrap_or(0);
                    let next_pos = if delta > 0 {
                        (cur_pos + 1).min(file_indices.len() - 1)
                    } else {
                        cur_pos.saturating_sub(1)
                    };
                    clicked = Some((file_indices[next_pos], Modifiers::NONE));
                }
            }
        }
        if keys && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Space)) {
            let list = &self.view.changes;
            let unstaged = list.selection(&[Section::Merge, Section::Changes]);
            if !unstaged.is_empty() {
                action = Some(Action::Stage(unstaged));
            } else {
                let staged = list.selection(&[Section::Staged]);
                if !staged.is_empty() {
                    action = Some(Action::Unstage(staged));
                }
            }
        }

        if let Some((row, modifiers)) = clicked
            && self.view.changes.click(row, modifiers)
            && let Some(Row { section, kind: RowKind::File(i), .. }) =
                self.view.changes.rows.get(row)
        {
            let change = self.view.changes.list(*section)[*i].clone();
            let staged = *section == Section::Staged;
            // A right click only selects; the menu opens the file.
            if ui.input(|i| i.pointer.primary_released()) && action.is_none() {
                action = Some(Action::Open(change, staged));
            }
        }
        if let Some(action) = action {
            self.changes_action(repo.clone(), action);
        }
    }

    fn changes_action(&mut self, repo: PathBuf, action: Action) {
        match action {
            Action::Open(change, staged) => self.open_change(change, staged),
            Action::OpenInNewTab(change, staged) => self.open_change_in_tab(change, staged, true),
            Action::OpenFile(path) => self.jobs.open_file(repo.join(path)),
            Action::OpenInTool(tool, path) => self.jobs.open_path_in_tool(tool, repo.join(path)),
            Action::Reveal(path) => self.jobs.reveal_in_explorer(repo.join(path)),
            Action::Stage(files) => self.stage(repo, files),
            Action::Unstage(files) => {
                let amend = self.repos.get(&repo).is_some_and(|s| s.amend);
                let op = if amend {
                    Op::UnstageAmend(paths(&files))
                } else {
                    Op::Unstage(paths(&files))
                };
                self.run_op(repo, op);
            }
            Action::Discard(changes) => {
                self.dialog = Some(Dialog::Discard { repo, changes });
            }
            Action::Stash(files) => {
                let mut options = StashOptions {
                    include_untracked: files.iter().any(|c| c.kind == ChangeKind::Untracked),
                    ..Default::default()
                };
                for c in &files {
                    options.paths.push(c.path.clone());
                    options.paths.extend(c.old_path.clone());
                }
                options.paths.sort();
                options.paths.dedup();
                self.run_op(repo, Op::StashSave(options));
            }
            Action::StashDialog(files) => self.new_stash_of(&files),
            Action::AddToGitignore(patterns) => self.run_op(repo, Op::AddToGitignore(patterns)),
            Action::PurgeAndIgnore(patterns) => {
                self.dialog = Some(Dialog::PurgeAndIgnore { repo, patterns });
            }
            Action::StageAll => {
                // "git add -A" would also mark conflicts as resolved.
                if self.view.changes.list(Section::Merge).is_empty() {
                    self.run_op(repo, Op::StageAll);
                } else {
                    let files = self.view.changes.list(Section::Changes).to_vec();
                    self.stage(repo, files);
                }
            }
            Action::UnstageAll => {
                let amend = self.repos.get(&repo).is_some_and(|s| s.amend);
                let op = if amend { Op::UnstageAllAmend } else { Op::UnstageAll };
                self.run_op(repo, op);
            }
            Action::History(path) => self.open_history(path),
            Action::Blame(path) => self.open_blame(path, None),
            Action::Toggle(section, dir) => {
                let list = &mut self.view.changes;
                match dir {
                    Some(dir) => {
                        let key = (section, dir);
                        if !list.folded.remove(&key) {
                            list.folded.insert(key);
                        }
                    }
                    None => {
                        if !list.collapsed.remove(&section) {
                            list.collapsed.insert(section);
                        }
                    }
                }
                list.layout(self.config.flat_changes);
            }
        }
    }

    /// Staging a conflicted file declares it resolved, so that is confirmed.
    fn stage(&mut self, repo: PathBuf, files: Vec<FileChange>) {
        if files.is_empty() {
            return;
        }
        let conflicts = files.iter().filter(|c| c.kind == ChangeKind::Conflicted).count();
        let op = Op::Stage(paths(&files));
        if conflicts > 0 {
            let mut dialog = Dialog::confirm(repo, op);
            dialog.set_text(format!(
                "Mark {conflicts} conflicted file(s) as resolved, with their current content?"
            ));
            self.dialog = Some(dialog);
        } else {
            self.run_op(repo, op);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn change(path: &str, kind: ChangeKind) -> FileChange {
        FileChange { path: path.into(), old_path: None, kind }
    }

    fn built(staged: &[&str], unstaged: &[&str]) -> Changes {
        let list = |l: &[&str]| l.iter().map(|p| change(p, ChangeKind::Modified)).collect();
        let status =
            RepoStatus { staged: list(staged), unstaged: list(unstaged), ..Default::default() };
        let mut changes = Changes::default();
        changes.sync(&status, &status.staged, 1, false);
        changes
    }

    fn shown(c: &Changes) -> Vec<String> {
        c.rows
            .iter()
            .map(|r| {
                let text = match &r.kind {
                    RowKind::Header => r.section.title().to_owned(),
                    RowKind::Folder { label, .. } => format!("[{label}]"),
                    RowKind::File(i) => widgets::split_path(&c.list(r.section)[*i].path).1.into(),
                };
                format!("{}{text}", " ".repeat(r.depth))
            })
            .collect()
    }

    #[test]
    fn tree_compacts_single_folders_and_keeps_empty_headers() {
        let c = built(
            &[],
            &[
                "readme.md",
                "src/Services/CustomerSpecific/a.cs",
                "src/Services/CustomerSpecific/b.cs",
                "web/x/y.ts",
                "web/z.ts",
            ],
        );
        assert_eq!(
            shown(&c),
            [
                "Staged Changes",
                "Changes",
                "[src\\Services\\CustomerSpecific]",
                " a.cs",
                " b.cs",
                "[web]",
                " [x]",
                "  y.ts",
                " z.ts",
                "readme.md",
            ]
        );
    }

    #[test]
    fn selection_ranges_and_follows_moves() {
        let mut c = built(&[], &["a", "b", "c"]);
        let (ctrl, shift) = (Modifiers::COMMAND, Modifiers::SHIFT);
        assert!(c.click(2, Modifiers::NONE));
        assert!(!c.click(4, shift));
        assert_eq!(c.targets(Section::Changes, 1).len(), 3);
        c.click(3, ctrl);
        assert_eq!(c.selection(&[Section::Changes]).len(), 2);
        assert_eq!(c.targets(Section::Changes, 1).len(), 1, "unselected row acts alone");

        let status = RepoStatus {
            staged: vec![change("a", ChangeKind::Modified)],
            unstaged: vec![change("b", ChangeKind::Modified), change("c", ChangeKind::Conflicted)],
            ..Default::default()
        };
        c.sync(&status, &status.staged, 2, false);
        assert!(c.is_selected(Section::Staged, "a"));
        assert!(c.is_selected(Section::Merge, "c"));
        assert_eq!(shown(&c)[..2], ["Merge Changes", "c"]);
    }
}
