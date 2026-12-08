//! Left sidebar: all repositories with their pending work at a glance.
use crate::app::{App, RepoState, path_key, repo_name};
use crate::git::BulkOp;
use crate::launcher::Tool;
use crate::theme::Palette;
use crate::ui::dialogs::Dialog;
use crate::ui::fonts::semibold;
use crate::ui::widgets::{self, Icon};
use egui::{FontId, Key, Modifiers, Rect, RichText, Sense, pos2, vec2};
use std::collections::HashSet;
use std::path::PathBuf;

const ROW: f32 = 46.0;

struct Row {
    path: PathBuf,
    name: String,
    favorite: bool,
    /// A linked worktree shown under its repository.
    child: bool,
}

enum RowAction {
    Select,
    Open(Tool),
    ToggleFavorite,
    CopyPath,
    Remove,
    Pin,
}

fn has_work(state: &RepoState) -> bool {
    state.operation.is_some()
        || state
            .status
            .as_ref()
            .is_some_and(|s| s.change_count() > 0 || s.ahead > 0)
}

impl App {
    /// Filtered repositories, favorites first, each followed by its linked worktrees.
    fn visible_repos(&self) -> Vec<Row> {
        let needle = self.filter.trim().to_lowercase();
        let matches = |path: &PathBuf| {
            needle.is_empty() || path.to_string_lossy().to_lowercase().contains(&needle)
        };
        let busy = |path: &PathBuf| !self.only_changes || self.repos.get(path).is_some_and(has_work);
        let listed: HashSet<String> =
            self.config.repos.iter().map(|r| path_key(&r.path)).collect();
        let mut entries: Vec<_> = self.config.repos.iter().collect();
        entries.sort_by_cached_key(|r| (!r.favorite, repo_name(&r.path).to_lowercase()));

        let mut rows = Vec::new();
        for entry in entries {
            let parent_hit = matches(&entry.path);
            let linked = self.repos.get(&entry.path).map(|s| s.linked.as_slice());
            let children: Vec<&PathBuf> = linked
                .unwrap_or_default()
                .iter()
                .filter(|p| !listed.contains(&path_key(p)))
                .filter(|p| (parent_hit || matches(p)) && busy(p))
                .collect();
            if children.is_empty() && !(parent_hit && busy(&entry.path)) {
                continue;
            }
            let row = |path: &PathBuf, favorite, child| Row {
                path: path.clone(),
                name: repo_name(path),
                favorite,
                child,
            };
            rows.push(row(&entry.path, entry.favorite, false));
            rows.extend(children.into_iter().map(|p| row(p, false, true)));
        }
        rows
    }

    pub(crate) fn repos_ui(&mut self, ui: &mut egui::Ui) {
        let p = Palette::of(ui);
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("REPOSITORIES")
                    .font(semibold(11.5))
                    .color(p.text_dim),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if widgets::icon_button(ui, Icon::Close, "Hide Repositories sidebar (Ctrl+1)").clicked() {
                    self.toggle_repos_sidebar();
                }
                if widgets::icon_button(ui, Icon::Folder, "Scan a folder for repositories").clicked()
                {
                    self.pick = Some(true);
                }
                let add = widgets::icon_button(ui, Icon::Plus, "Add, clone or create");
                egui::Popup::menu(&add).show(|ui| {
                    ui.set_min_width(190.0);
                    if ui.button("Add existing repository…").clicked() {
                        self.pick = Some(false);
                        ui.close();
                    }
                    if ui.button("Clone repository…").clicked() {
                        self.new_clone();
                        ui.close();
                    }
                    if ui.button("New repository…").clicked() {
                        self.dialog = Some(Dialog::Init { path: String::new() });
                        ui.close();
                    }
                });
                if self.cloning > 0 {
                    ui.add(egui::Spinner::new().size(14.0))
                        .on_hover_text("Cloning…");
                }
                if self.scanning > 0 {
                    ui.add(egui::Spinner::new().size(14.0))
                        .on_hover_text("Scanning…");
                }
            });
        });

        // Arrow keys and Enter drive the list while the search box has focus.
        let search_id = egui::Id::unique("repo-search");
        let focused = ui.memory(|m| m.has_focus(search_id));
        let (mut up, mut down) = (false, false);
        if focused {
            ui.input_mut(|i| {
                up = i.consume_key(Modifiers::NONE, Key::ArrowUp);
                down = i.consume_key(Modifiers::NONE, Key::ArrowDown);
            });
        }
        let search = ui.add(
            egui::TextEdit::singleline(&mut self.filter)
                .id(search_id)
                .hint_text("Search  (Ctrl+P)")
                .desired_width(f32::INFINITY)
                .margin(egui::Margin::symmetric(8, 5)),
        );
        if std::mem::take(&mut self.focus_filter) {
            search.request_focus();
        }
        if search.changed() {
            self.cursor = 0;
        }

        let with_work = self.repos.values().filter(|s| has_work(s)).count();
        ui.horizontal(|ui| {
            ui.checkbox(&mut self.only_changes, "Only with changes")
                .on_hover_text("Uncommitted or unpushed work");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(
                    RichText::new(format!("{with_work} / {}", self.repos.len()))
                        .small()
                        .color(p.text_dim),
                )
                .on_hover_text("Repositories with pending work / all");
            });
        });
        let running = self.bulk.as_ref().is_some_and(|b| b.running());
        ui.horizontal(|ui| {
            let width = (ui.available_width() - ui.spacing().item_spacing.x) / 2.0;
            for (op, label, tip) in [
                (BulkOp::Fetch, "Fetch all", "Fetch every repository and worktree"),
                (BulkOp::PullFfOnly, "Pull all", "Fast-forward every branch that can be"),
            ] {
                let button = egui::Button::new(label).min_size(vec2(width, 26.0));
                if ui
                    .add_enabled(!self.repos.is_empty(), button)
                    .on_hover_text(tip)
                    .clicked()
                {
                    self.start_bulk(op);
                }
            }
        });
        if running && self.bulk.as_ref().is_some_and(|b| !b.open) {
            ui.label(RichText::new("Still running…").small().color(p.text_dim));
        }
        ui.add_space(2.0);

        let rows = self.visible_repos();
        self.cursor = self.cursor.min(rows.len().saturating_sub(1));
        if up {
            self.cursor = self.cursor.saturating_sub(1);
        }
        if down && self.cursor + 1 < rows.len() {
            self.cursor += 1;
        }
        let keyboard = focused || search.lost_focus();
        let mut action: Option<(PathBuf, RowAction)> = None;
        if search.lost_focus()
            && ui.input(|i| i.key_pressed(Key::Enter))
            && let Some(row) = rows.get(self.cursor)
        {
            action = Some((row.path.clone(), RowAction::Select));
            self.filter.clear();
        }

        if rows.is_empty() {
            let text = if self.repos.is_empty() {
                "No repositories yet."
            } else if self.only_changes && self.filter.is_empty() {
                "Everything is committed and pushed."
            } else {
                "No matching repository."
            };
            ui.add_space(12.0);
            ui.vertical_centered(|ui| ui.colored_label(p.text_dim, text));
        }

        ui.spacing_mut().item_spacing.y = 0.0;
        let mut area = egui::ScrollArea::vertical()
            .id_salt("repo-list")
            .auto_shrink([false, false]);
        if up || down {
            // Keep the keyboard cursor in view.
            let target = self.cursor as f32 * ROW - ui.available_height() / 2.0;
            area = area.vertical_scroll_offset(target.max(0.0));
        }
        area.show_rows(ui, ROW, rows.len(), |ui, range| {
            for index in range {
                let row = &rows[index];
                let (rect, response) =
                    ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::click());
                let selected = self.config.selected.as_ref() == Some(&row.path);
                let highlighted = keyboard && !self.filter.is_empty() && index == self.cursor;
                self.paint_repo_row(ui, rect, row, selected, response.hovered() || highlighted);

                if response.clicked() {
                    action = Some((row.path.clone(), RowAction::Select));
                }
                response.context_menu(|ui| {
                    ui.set_min_width(190.0);
                    let mut pick = |ui: &mut egui::Ui, label: String, choice: RowAction| {
                        if ui.button(label).clicked() {
                            action = Some((row.path.clone(), choice));
                            ui.close();
                        }
                    };
                    for &tool in &self.tools {
                        pick(ui, format!("Open in {}", tool.label()), RowAction::Open(tool));
                    }
                    ui.separator();
                    if row.child {
                        pick(ui, "Add to sidebar".into(), RowAction::Pin);
                        pick(ui, "Copy path".into(), RowAction::CopyPath);
                        return;
                    }
                    let favorite = if row.favorite {
                        "Remove from favorites"
                    } else {
                        "Add to favorites"
                    };
                    pick(ui, favorite.into(), RowAction::ToggleFavorite);
                    pick(ui, "Copy path".into(), RowAction::CopyPath);
                    pick(ui, "Remove from list".into(), RowAction::Remove);
                });
                response.on_hover_text(row.path.display().to_string());
            }
        });

        if let Some((path, choice)) = action {
            match choice {
                RowAction::Select => {
                    if self.config.selected.as_ref() != Some(&path) {
                        let ctx = ui.ctx().clone();
                        self.select(&ctx, path);
                    }
                }
                RowAction::Open(tool) => self.jobs.open_tool(tool, path),
                RowAction::ToggleFavorite => {
                    if let Some(entry) = self.config.repos.iter_mut().find(|r| r.path == path) {
                        entry.favorite = !entry.favorite;
                        self.save_config();
                    }
                }
                RowAction::CopyPath => ui.ctx().copy_text(path.display().to_string()),
                RowAction::Pin => self.jobs.add_repo(path, false),
                RowAction::Remove => {
                    let ctx = ui.ctx().clone();
                    self.remove_repo(&ctx, &path);
                }
            }
        }
    }

    fn paint_repo_row(&self, ui: &egui::Ui, rect: Rect, row: &Row, selected: bool, hover: bool) {
        let p = Palette::of(ui);
        let painter = ui.painter();
        let mut rect = rect;
        if row.child {
            // Tree connector to the repository above.
            let line = egui::Stroke::new(1.0, p.text_dim.gamma_multiply(0.45));
            let x = rect.left() + 8.0;
            painter.line_segment([pos2(x, rect.top()), pos2(x, rect.center().y)], line);
            painter.line_segment([pos2(x, rect.center().y), pos2(x + 7.0, rect.center().y)], line);
            rect.min.x += 17.0;
        }
        let card = rect.shrink2(vec2(0.0, 1.0));
        if selected {
            painter.rect_filled(card, 7.0, p.selected);
            let bar = Rect::from_min_size(card.min + vec2(0.0, 9.0), vec2(3.0, card.height() - 18.0));
            painter.rect_filled(bar, 2.0, p.accent);
        } else if hover {
            painter.rect_filled(card, 7.0, p.hover);
        }
        let Some(state) = self.repos.get(&row.path) else {
            return;
        };

        let top = rect.top() + 15.0;
        let bottom = rect.bottom() - 14.0;
        let mut right = rect.right() - 8.0;
        let mut right_bottom = right;

        if let Some(status) = &state.status {
            let count = status.change_count();
            if count > 0 {
                right -= widgets::badge(
                    painter,
                    right,
                    top,
                    &count.to_string(),
                    p.modified.gamma_multiply(0.18),
                    p.modified,
                ) + 6.0;
            }
            let mut sync = String::new();
            if status.ahead > 0 {
                sync.push_str(&format!("↑{}", status.ahead));
            }
            if status.behind > 0 {
                sync.push_str(&format!(" ↓{}", status.behind));
            }
            if !sync.is_empty() {
                let drawn = painter.text(
                    pos2(right_bottom, bottom),
                    egui::Align2::RIGHT_CENTER,
                    sync.trim(),
                    semibold(11.5),
                    p.accent,
                );
                right_bottom = drawn.left() - 6.0;
            }
        }
        if state.busy() {
            let spot = Rect::from_center_size(pos2(right - 7.0, top), vec2(12.0, 12.0));
            egui::Spinner::new().paint_at(ui, spot);
            right -= 20.0;
        }

        let mut left = rect.left() + 11.0;
        if row.favorite {
            widgets::paint_star(painter, pos2(left + 5.0, top), 6.0, p.modified, true);
            left += 15.0;
        }
        widgets::text_line(
            painter,
            pos2(left, top),
            right - left,
            &[(&row.name, semibold(13.5), p.text)],
        );

        let (line, color) = if let Some(operation) = state.operation {
            (format!("{operation} in progress"), p.conflict)
        } else if state.error.is_some() {
            ("unavailable".to_owned(), p.deleted)
        } else if let Some(status) = &state.status {
            let detached = if status.detached { "detached at " } else { "" };
            (format!("{detached}{}", status.branch), p.text_dim)
        } else {
            ("…".to_owned(), p.text_dim)
        };
        let left = rect.left() + 11.0;
        widgets::text_line(
            painter,
            pos2(left, bottom),
            right_bottom - left,
            &[(&line, FontId::proportional(11.5), color)],
        );
    }

    /// Clone dialog, defaulting to the folder the current repository lives in.
    pub(crate) fn new_clone(&mut self) {
        let parent = self
            .selected()
            .and_then(|p| p.parent())
            .map(|p| p.display().to_string())
            .unwrap_or_default();
        self.dialog = Some(Dialog::Clone {
            url: String::new(),
            parent,
            name: String::new(),
            name_edited: false,
        });
    }
}
