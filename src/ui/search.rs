//! "Search in files": the VS Code style panel that looks for text in the files
//! of the repository and lists the hits grouped by file.
use crate::app::App;
use crate::git::{self, SearchLine, SearchQuery};
use crate::theme::{Palette, Radius, Space, TextSize};
use crate::ui::features::Goto;
use crate::ui::files::FileViewMode;
use crate::ui::fonts::semibold;
use crate::ui::jobs::Data;
use crate::ui::nav::Page;
use crate::ui::widgets::{self, Icon, Pointer as _};
use egui::epaint::text::TextFormat;
use egui::{FontId, RichText, Sense, pos2, vec2};
use std::collections::HashSet;
use std::ops::Range;
use std::time::{Duration, Instant};

const ROW: f32 = 22.0;
/// Typing pauses this long before the search starts.
const DEBOUNCE: Duration = Duration::from_millis(250);
/// Characters of context kept before the first match of a line.
const CONTEXT: usize = 24;

#[derive(Default)]
pub struct SearchPanel {
    pub open: bool,
    pub query: SearchQuery,
    show_filters: bool,
    collapsed: HashSet<String>,
    focus: bool,
    /// Last edit, until the search for it was started.
    dirty: Option<Instant>,
    selected: Option<(String, usize)>,
}

enum Row {
    File(usize),
    Line(usize, usize),
}

/// Text of a hit as shown in the list: no indentation, and cut in front of the
/// first match when that sits far to the right. Ranges are shifted to fit.
fn window(line: &SearchLine) -> (String, Vec<Range<usize>>) {
    let text = line.text.trim_end();
    let lead = text.len() - text.trim_start().len();
    let first = line.ranges.first().map_or(lead, |r| r.start);
    let mut start = lead.min(first);
    let mut prefix = "";
    if first > start + CONTEXT {
        start = first - CONTEXT;
        while !text.is_char_boundary(start) {
            start += 1;
        }
        prefix = "…";
    }
    let shown = format!("{prefix}{}", &text[start..]);
    let ranges = line
        .ranges
        .iter()
        .filter(|r| r.start >= start && r.end <= text.len())
        .map(|r| r.start - start + prefix.len()..r.end - start + prefix.len())
        .collect();
    (shown, ranges)
}

/// A small "Aa" / "ab" / ".*" button. Returns whether it was clicked.
fn toggle(ui: &mut egui::Ui, label: &str, tip: &str, on: &mut bool) -> bool {
    let p = Palette::of(ui);
    let (rect, response) = ui.allocate_exact_size(vec2(24.0, 24.0), Sense::click());
    let response = response.pointer().on_hover_text(tip);
    if *on {
        ui.painter().rect_filled(rect, Radius::MD, p.accent.gamma_multiply(0.25));
        ui.painter().rect_stroke(
            rect,
            Radius::MD,
            egui::Stroke::new(1.0, p.accent.gamma_multiply(0.7)),
            egui::StrokeKind::Inside,
        );
    } else if response.hovered() {
        ui.painter().rect_filled(rect, Radius::MD, p.hover);
    }
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        label,
        semibold(TextSize::SM),
        if *on { p.text } else { p.text_dim },
    );
    let clicked = response.clicked();
    if clicked {
        *on = !*on;
    }
    clicked
}

impl App {
    pub(crate) fn open_search(&mut self) {
        if self.selected().is_none() {
            return;
        }
        self.search.open = true;
        self.search.focus = true;
        if self.page != Page::Files {
            self.go(Page::Files);
        }
    }

    pub(crate) fn toggle_search(&mut self) {
        if self.search.open {
            self.search.open = false;
        } else {
            self.open_search();
        }
    }

    fn run_search(&mut self) {
        self.search.dirty = None;
        let Some(repo) = self.selected().cloned() else {
            return;
        };
        if self.search.query.pattern.is_empty() {
            self.view.search_results = Default::default();
            return;
        }
        let query = self.search.query.clone();
        let id = self.id();
        self.view.search_results.start(id);
        self.jobs.load(id, move || Data::Search(git::search_content(&repo, &query)));
    }

    /// Open a hit in the Files page, scrolled to its line, with all hits of the file marked.
    fn open_search_hit(&mut self, path: String, line: usize) {
        let marks = self
            .view
            .search_results
            .items()
            .and_then(|r| r.files.iter().find(|f| f.path == path))
            .map(|f| f.lines.iter().map(|l| (l.line, l.ranges.clone())).collect())
            .unwrap_or_default();
        self.search.selected = Some((path.clone(), line));
        self.open_repo_file(path);
        self.view.files.mode = FileViewMode::Code;
        self.view.files.goto = Some(Goto { line, marks });
    }

    pub(crate) fn search_ui(&mut self, ui: &mut egui::Ui) {
        let p = Palette::of(ui);
        let mut changed = false;
        let mut run_now = false;
        let mut close = false;
        let mut collapse_all = None;

        let any_expanded = self
            .view
            .search_results
            .items()
            .is_some_and(|r| r.files.iter().any(|f| !self.search.collapsed.contains(&f.path)));
        ui.horizontal(|ui| {
            ui.label(RichText::new("SEARCH").font(semibold(TextSize::SM)).color(p.text_dim));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if widgets::icon_button(ui, Icon::Close, "Close").clicked() {
                    close = true;
                }
                let (icon, tip) = if any_expanded {
                    (Icon::ChevronUp, "Collapse all")
                } else {
                    (Icon::ChevronDown, "Expand all")
                };
                if widgets::icon_button(ui, icon, tip).clicked() {
                    collapse_all = Some(any_expanded);
                }
                if widgets::icon_button(ui, Icon::Refresh, "Search again").clicked() {
                    run_now = true;
                }
            });
        });
        ui.add_space(Space::XS);

        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            let width = ui.available_width() - 3.0 * 26.0 - 4.0;
            let edit = ui.add(
                egui::TextEdit::singleline(&mut self.search.query.pattern)
                    .hint_text("Search")
                    .desired_width(width)
                    .margin(egui::Margin::symmetric(6, 5)),
            );
            if std::mem::take(&mut self.search.focus) {
                edit.request_focus();
            }
            changed |= edit.changed();
            if edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                run_now = true;
                edit.request_focus();
            }
            let q = &mut self.search.query;
            changed |= toggle(ui, "Aa", "Match Case", &mut q.case_sensitive);
            changed |= toggle(ui, "ab", "Match Whole Word", &mut q.whole_word);
            changed |= toggle(ui, ".*", "Use Regular Expression", &mut q.regex);
        });

        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if widgets::icon_button(ui, Icon::More, "Toggle Search Details").clicked() {
                    self.search.show_filters = !self.search.show_filters;
                }
            });
        });
        if self.search.show_filters {
            let q = &mut self.search.query;
            for (label, hint, value) in [
                ("files to include", "e.g. *.cs, src/**", &mut q.include),
                ("files to exclude", "e.g. **/bin, *.min.js", &mut q.exclude),
            ] {
                ui.label(RichText::new(label).font(FontId::proportional(TextSize::XS)).color(p.text_dim));
                let edit = ui.add(
                    egui::TextEdit::singleline(value)
                        .hint_text(hint)
                        .desired_width(f32::INFINITY)
                        .margin(egui::Margin::symmetric(6, 5)),
                );
                widgets::active_filter_border(ui, &edit, !value.trim().is_empty());
                changed |= edit.changed();
                if edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    run_now = true;
                }
            }
        }

        if close {
            self.search.open = false;
        }
        if let Some(collapse) = collapse_all {
            self.search.collapsed = match (collapse, self.view.search_results.items()) {
                (true, Some(r)) => r.files.iter().map(|f| f.path.clone()).collect(),
                _ => HashSet::new(),
            };
        }
        if changed {
            self.search.dirty = Some(Instant::now());
        }
        if run_now {
            self.run_search();
        } else if let Some(at) = self.search.dirty {
            match DEBOUNCE.checked_sub(at.elapsed()) {
                Some(left) => ui.ctx().request_repaint_after(left),
                None => self.run_search(),
            }
        } else if self.view.search_results.data.is_none()
            && !self.view.search_results.loading
            && !self.search.query.pattern.is_empty()
        {
            // Another repository was selected.
            self.run_search();
        }

        ui.add_space(Space::XS);
        let slot = &self.view.search_results;
        let results = match &slot.data {
            Some(Ok(r)) => Some(r),
            Some(Err(e)) => {
                ui.add(egui::Label::new(RichText::new(e).color(p.deleted)).wrap());
                return;
            }
            None => None,
        };
        ui.horizontal(|ui| {
            let summary = match results {
                Some(r) if r.files.is_empty() => "No results found.".to_string(),
                Some(r) => format!(
                    "{} result{} in {} file{}{}",
                    r.matches,
                    if r.matches == 1 { "" } else { "s" },
                    r.files.len(),
                    if r.files.len() == 1 { "" } else { "s" },
                    if r.truncated { " (list is cut)" } else { "" },
                ),
                None => String::new(),
            };
            ui.label(RichText::new(summary).font(FontId::proportional(TextSize::SM)).color(p.text_dim));
            if slot.loading {
                ui.add(egui::Spinner::new().size(12.0));
            }
        });
        let Some(results) = results else {
            return;
        };

        let mut rows = Vec::new();
        for (fi, file) in results.files.iter().enumerate() {
            rows.push(Row::File(fi));
            if !self.search.collapsed.contains(&file.path) {
                rows.extend((0..file.lines.len()).map(|li| Row::Line(fi, li)));
            }
        }

        let mut toggle_file = None;
        let mut open = None;
        let selected = self.search.selected.clone();
        ui.spacing_mut().item_spacing.y = 0.0;
        egui::ScrollArea::vertical()
            .id_salt("search-results")
            .auto_shrink([false, false])
            .show_rows(ui, ROW, rows.len(), |ui, range| {
                for row in &rows[range] {
                    let (rect, response) =
                        ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::click());
                    let response = response.pointer();
                    let y = rect.center().y;
                    match *row {
                        Row::File(fi) => {
                            let file = &results.files[fi];
                            if response.hovered() {
                                ui.painter().rect_filled(rect, Radius::MD, p.hover);
                            }
                            let collapsed = self.search.collapsed.contains(&file.path);
                            let chevron = if collapsed { Icon::ChevronRight } else { Icon::ChevronDown };
                            widgets::paint_icon(
                                ui.painter(),
                                egui::Rect::from_center_size(pos2(rect.left() + 10.0, y), vec2(12.0, 12.0)),
                                chevron,
                                p.text_dim,
                            );
                            let (dir, name) = file.path.rsplit_once('/').unwrap_or(("", &file.path));
                            let badge = widgets::badge(
                                ui.painter(),
                                rect.right() - 8.0,
                                y,
                                &file.matches.to_string(),
                                p.border,
                                p.text_dim,
                            );
                            widgets::text_line(
                                ui.painter(),
                                pos2(rect.left() + 22.0, y),
                                rect.width() - 22.0 - badge - 14.0,
                                &[
                                    (name, semibold(TextSize::SM), p.text),
                                    ("  ", FontId::proportional(TextSize::XS), p.text_dim),
                                    (dir, FontId::proportional(TextSize::XS), p.text_dim),
                                ],
                            );
                            if response.clicked() {
                                toggle_file = Some(file.path.clone());
                            }
                            response.on_hover_text(&file.path);
                        }
                        Row::Line(fi, li) => {
                            let file = &results.files[fi];
                            let line = &file.lines[li];
                            let is_selected =
                                selected.as_ref().is_some_and(|(p, l)| *p == file.path && *l == line.line);
                            if is_selected {
                                ui.painter().rect_filled(rect, Radius::MD, p.selected);
                            } else if response.hovered() {
                                ui.painter().rect_filled(rect, Radius::MD, p.hover);
                            }
                            let (text, ranges) = window(line);
                            let font = FontId::proportional(TextSize::SM);
                            let mut job = widgets::elided(rect.width() - 30.0, &[]);
                            let mut cuts: Vec<usize> = vec![0, text.len()];
                            cuts.extend(ranges.iter().flat_map(|r| [r.start, r.end]));
                            cuts.retain(|&c| text.is_char_boundary(c));
                            cuts.sort_unstable();
                            cuts.dedup();
                            for pair in cuts.windows(2) {
                                let mut format = TextFormat::simple(font.clone(), p.text);
                                if ranges.iter().any(|r| r.start <= pair[0] && pair[1] <= r.end) {
                                    format.background = p.modified.gamma_multiply(0.4);
                                }
                                job.append(&text[pair[0]..pair[1]], 0.0, format);
                            }
                            let galley = ui.painter().layout_job(job);
                            ui.painter().galley(
                                pos2(rect.left() + 26.0, y - galley.size().y / 2.0),
                                galley,
                                p.text,
                            );
                            if response.clicked() {
                                open = Some((file.path.clone(), line.line));
                            }
                            response.on_hover_text(format!("{}:{}", file.path, line.line));
                        }
                    }
                }
            });

        if let Some(path) = toggle_file
            && !self.search.collapsed.remove(&path)
        {
            self.search.collapsed.insert(path);
        }
        if let Some((path, line)) = open {
            self.open_search_hit(path, line);
        }
    }
}
