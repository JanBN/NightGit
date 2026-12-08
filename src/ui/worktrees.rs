//! Worktrees page.
use crate::app::{App, repo_name};
use crate::git::Worktree;
use crate::launcher::Tool;
use crate::theme::Palette;
use crate::ui::dialogs::{Dialog, TreeMode};
use crate::ui::fonts::semibold;
use crate::ui::jobs::Op;
use crate::ui::nav::slot_content;
use crate::ui::widgets::{self, Icon};
use egui::{FontId, RichText, pos2};
use std::path::{Path, PathBuf};

const ROW: f32 = 52.0;

enum Action {
    Open(PathBuf),
    Tool(Tool, PathBuf),
    Pin(PathBuf),
    Lock(PathBuf),
    Unlock(PathBuf),
    Remove(PathBuf, usize, bool),
}

/// Suggested folder for a new worktree: a sibling of the repository.
pub fn suggested_path(main: &Path, branch: &str) -> String {
    let slug: String = branch
        .chars()
        .map(|c| if c.is_alphanumeric() || c == '-' || c == '.' { c } else { '-' })
        .collect();
    let name = if slug.is_empty() { "worktree".to_owned() } else { slug };
    let folder = format!("{}-{name}", repo_name(main));
    main.parent().unwrap_or(main).join(folder).display().to_string()
}

fn menu(ui: &mut egui::Ui, t: &Worktree, out: &mut Option<Action>) {
    ui.set_min_width(200.0);
    let path = || t.path.clone();
    let mut item = |ui: &mut egui::Ui, label: &str, enabled: bool, action: Action| {
        if ui.add_enabled(enabled, egui::Button::new(label)).clicked() {
            *out = Some(action);
            ui.close();
        }
    };
    let exists = t.prunable.is_none() && !t.bare;
    item(ui, "Open here", exists && !t.is_current, Action::Open(path()));
    item(ui, "Add to sidebar", exists, Action::Pin(path()));
    ui.separator();
    if t.locked.is_some() {
        item(ui, "Unlock", !t.is_main, Action::Unlock(path()));
    } else {
        item(ui, "Lock…", !t.is_main, Action::Lock(path()));
    }
    let removable = !t.is_main && !t.is_current;
    let remove = Action::Remove(path(), t.dirty.unwrap_or(0), t.locked.is_some());
    item(ui, "Remove…", removable, remove);
    ui.separator();
    if ui.button("Copy path").clicked() {
        ui.ctx().copy_text(t.path.display().to_string());
        ui.close();
    }
}

impl App {
    /// Dialog to add a worktree, optionally for an existing branch.
    pub(crate) fn new_worktree(&mut self, branch: Option<String>) {
        let Some(repo) = self.selected().cloned() else {
            return;
        };
        let main = self.main_tree_of(&repo);
        let mode = if branch.is_some() { TreeMode::Branch } else { TreeMode::NewBranch };
        let branch = branch.unwrap_or_default();
        let path = suggested_path(&main, &branch);
        self.dialog = Some(Dialog::WorktreeAdd {
            repo,
            main,
            mode,
            branch,
            name: String::new(),
            start: "HEAD".into(),
            path,
            path_edited: false,
        });
    }

    /// Switch to a folder that is (or should become) part of the sidebar.
    pub(crate) fn open_path(&mut self, path: PathBuf) {
        match self.known_repo(&path) {
            Some(known) => {
                let ctx = self.ctx.clone();
                self.select(&ctx, known);
            }
            None => self.jobs.add_repo(path, false),
        }
    }

    pub(crate) fn worktrees_ui(&mut self, ui: &mut egui::Ui) {
        let p = Palette::of(ui);
        let Some(repo) = self.selected().cloned() else {
            return;
        };
        let idle = self.repos.get(&repo).is_some_and(|s| s.task.is_none());
        let loading = self.view.worktree_list.loading;
        let mut add = false;
        let mut prune = false;
        let prunable = self
            .view
            .worktree_list
            .items()
            .is_some_and(|l| l.iter().any(|t| t.prunable.is_some()));
        widgets::page_header(ui, "Worktrees", loading, |ui| {
            add = ui.add_enabled(idle, egui::Button::new("Add worktree…")).clicked();
            prune = ui
                .add_enabled(idle && prunable, egui::Button::new("Prune…"))
                .on_hover_text("Forget worktrees whose folders are gone")
                .clicked();
        });
        if add {
            self.new_worktree(None);
        }
        if prune {
            self.dialog = Some(Dialog::confirm(repo.clone(), Op::WorktreePrune));
        }

        let mut action = None;
        let tools = &self.tools;
        let Some(list) = slot_content(ui, &self.view.worktree_list) else {
            return;
        };
        ui.spacing_mut().item_spacing.y = 0.0;
        egui::ScrollArea::vertical()
            .id_salt("worktree-list")
            .auto_shrink([false, false])
            .show_rows(ui, ROW, list.len(), |ui, range| {
                for t in &list[range] {
                    let (rect, response) = widgets::list_row(ui, ROW, t.is_current);
                    let (top, bottom) = (rect.top() + 17.0, rect.bottom() - 15.0);
                    let left = rect.left() + 12.0;
                    let painter = ui.painter().clone();
                    // Leave room for the buttons on the right.
                    let right = rect.right() - 190.0;
                    let name = repo_name(&t.path);
                    let galley = painter.layout_job(widgets::elided(
                        (right - left) * 0.5,
                        &[(&name, semibold(13.5), p.text)],
                    ));
                    let mut x = left + galley.size().x + 10.0;
                    painter.galley(pos2(left, top - galley.size().y / 2.0), galley, p.text);
                    let branch = match &t.branch {
                        Some(b) => b.clone(),
                        None if t.bare => "bare".into(),
                        None => format!("detached {}", t.head.get(..8).unwrap_or(&t.head)),
                    };
                    x += widgets::pill(&painter, x, top, &branch, p.accent);
                    if t.is_main {
                        x += widgets::pill(&painter, x, top, "main tree", p.text_dim);
                    }
                    if t.locked.is_some() {
                        x += widgets::pill(&painter, x, top, "locked", p.conflict);
                    }
                    if t.prunable.is_some() {
                        x += widgets::pill(&painter, x, top, "prunable", p.deleted);
                    }
                    match t.dirty {
                        Some(0) => {
                            widgets::pill(&painter, x, top, "clean", p.added);
                        }
                        Some(n) => {
                            widgets::pill(&painter, x, top, &format!("{n} changed"), p.modified);
                        }
                        None => {}
                    }
                    let path = t.path.display().to_string();
                    widgets::text_line(
                        &painter,
                        pos2(left, bottom),
                        right - left,
                        &[(&path, FontId::proportional(11.5), p.text_dim)],
                    );

                    widgets::row_actions(ui, rect, ("tree", &t.path), |ui| {
                        let more = widgets::icon_button(ui, Icon::More, "Worktree actions");
                        egui::Popup::menu(&more).show(|ui| menu(ui, t, &mut action));
                        let exists = t.prunable.is_none() && !t.bare;
                        ui.add_enabled_ui(exists, |ui| {
                            ui.menu_button("Open in", |ui| {
                                for &tool in tools {
                                    if ui.button(tool.label()).clicked() {
                                        action = Some(Action::Tool(tool, t.path.clone()));
                                        ui.close();
                                    }
                                }
                            });
                        });
                        if ui
                            .add_enabled(exists && !t.is_current, egui::Button::new("Switch"))
                            .on_hover_text("Work with this worktree in RustGit")
                            .clicked()
                        {
                            action = Some(Action::Open(t.path.clone()));
                        }
                    });
                    if response.double_clicked() && t.prunable.is_none() && !t.is_current {
                        action = Some(Action::Open(t.path.clone()));
                    }
                    response.context_menu(|ui| menu(ui, t, &mut action));
                }
            });
        if list.len() <= 1 {
            ui.add_space(14.0);
            ui.vertical_centered(|ui| {
                ui.label(
                    RichText::new("Add a worktree to check out another branch in its own folder.")
                        .color(p.text_dim),
                );
            });
        }

        match action {
            Some(Action::Open(path)) => self.open_path(path),
            Some(Action::Tool(tool, path)) => self.jobs.open_tool(tool, path),
            Some(Action::Pin(path)) => self.jobs.add_repo(path, false),
            Some(Action::Lock(path)) => {
                self.dialog = Some(Dialog::WorktreeLock { repo, path, reason: String::new() });
            }
            Some(Action::Unlock(path)) => self.run_op(repo, Op::WorktreeUnlock(path)),
            Some(Action::Remove(path, dirty, locked)) => {
                self.dialog =
                    Some(Dialog::WorktreeRemove { repo, path, dirty, locked, force: false });
            }
            None => {}
        }
    }
}
