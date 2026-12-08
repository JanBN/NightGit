//! Bottom panel with the selected commit: message, metadata and changed files.
use crate::app::App;
use crate::model::{ChangeKind, FileChange};
use crate::theme::Palette;
use crate::ui::fonts::semibold;
use crate::ui::nav::OverlayKind;
use crate::ui::widgets::{self, Icon};
use egui::{RichText, Sense, vec2};

pub struct Details {
    pub hash: String,
    pub files: Option<Result<Vec<FileChange>, String>>,
    pub message: Option<String>,
}

impl App {
    pub(crate) fn details_ui(&mut self, ui: &mut egui::Ui) {
        let Some(details) = &self.view.details else { return };
        let p = Palette::of(ui);
        let commit = self.view.commits.iter().find(|c| c.hash == details.hash);
        let mut close = false;
        let mut open_file: Option<(Vec<FileChange>, usize)> = None;
        let mut history = None;
        let mut blame = None;
        let mut new_branch = false;
        let mut new_tag = false;
        let mut cherry_pick = false;
        let mut revert = false;

        let left_width = (ui.available_width() * 0.5).clamp(220.0, 640.0);
        let height = ui.available_height();

        ui.horizontal_top(|ui| {
            ui.allocate_ui_with_layout(
                vec2(left_width, height),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    ui.set_min_size(vec2(left_width, height));
                    egui::ScrollArea::vertical()
                        .id_salt(("details-message", &details.hash))
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            let message = details
                                .message
                                .as_deref()
                                .or(commit.map(|c| c.subject.as_str()))
                                .unwrap_or("")
                                .trim();
                            let (subject, body) =
                                message.split_once('\n').unwrap_or((message, ""));
                            selectable(ui, RichText::new(subject).font(semibold(14.5)));
                            ui.add_space(4.0);
                            if let Some(c) = commit {
                                ui.horizontal_wrapped(|ui| {
                                    ui.label(&c.author);
                                    ui.label(RichText::new(&c.email).color(p.text_dim));
                                    ui.label(
                                        RichText::new(format!("·  {}", c.date)).color(p.text_dim),
                                    );
                                });
                            }
                            ui.horizontal(|ui| {
                                let short = details.hash.get(..10).unwrap_or(&details.hash);
                                ui.label(RichText::new(short).monospace().color(p.text_dim));
                                if ui.small_button("Copy hash").clicked() {
                                    ui.ctx().copy_text(details.hash.clone());
                                }
                                if ui.small_button("Branch…").clicked() {
                                    new_branch = true;
                                }
                                if ui.small_button("Tag…").clicked() {
                                    new_tag = true;
                                }
                                if ui.small_button("Cherry-pick").clicked() {
                                    cherry_pick = true;
                                }
                                if ui.small_button("Revert").clicked() {
                                    revert = true;
                                }
                            });
                            if !body.trim().is_empty() {
                                ui.add_space(6.0);
                                selectable(ui, RichText::new(body.trim()));
                            }
                        });
                },
            );
            ui.separator();
            ui.vertical(|ui| {
                ui.horizontal(|ui| {
                    let count = match &details.files {
                        Some(Ok(f)) => format!("{} changed file(s)", f.len()),
                        _ => "Changed files".into(),
                    };
                    ui.label(RichText::new(count).font(semibold(12.5)).color(p.text_dim));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        close = widgets::icon_button(ui, Icon::Close, "Close (Esc)").clicked();
                    });
                });
                match &details.files {
                    None => {
                        ui.spinner();
                    }
                    Some(Err(e)) => {
                        ui.label(RichText::new(e).color(p.deleted));
                    }
                    Some(Ok(files)) => {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        let open = match self.view.overlay.as_ref().map(|o| &o.kind) {
                            Some(OverlayKind::CommitFile { hash, path })
                                if *hash == details.hash =>
                            {
                                Some(path)
                            }
                            _ => None,
                        };
                        egui::ScrollArea::vertical()
                            .id_salt(("details-files", &details.hash))
                            .auto_shrink([false, false])
                            .show_rows(ui, 24.0, files.len(), |ui, range| {
                                for idx in range {
                                    let file = &files[idx];
                                    let (rect, response) = ui.allocate_exact_size(
                                        vec2(ui.available_width(), 24.0),
                                        Sense::click(),
                                    );
                                    if open == Some(&file.path) {
                                        ui.painter().rect_filled(rect, 5.0, p.selected);
                                    } else if response.hovered() {
                                        ui.painter().rect_filled(rect, 5.0, p.hover);
                                    }
                                    widgets::file_row(ui, rect, file, 0.0);
                                    let tip = match &file.old_path {
                                        Some(old) => format!("{old} → {}", file.path),
                                        None => file.path.clone(),
                                    };
                                    let response = response.on_hover_text(tip);
                                    if response.clicked() {
                                        open_file = Some((files.clone(), idx));
                                    }
                                    response.context_menu(|ui| {
                                        if ui.button("Open diff").clicked() {
                                            open_file = Some((files.clone(), idx));
                                            ui.close();
                                        }
                                        if ui.button("File history").clicked() {
                                            history = Some(file.path.clone());
                                            ui.close();
                                        }
                                        let exists = file.kind != ChangeKind::Deleted;
                                        let button = egui::Button::new("Blame at this commit");
                                        if ui.add_enabled(exists, button).clicked() {
                                            blame = Some(file.path.clone());
                                            ui.close();
                                        }
                                        if ui.button("Copy path").clicked() {
                                            ui.ctx().copy_text(file.path.clone());
                                            ui.close();
                                        }
                                    });
                                }
                            });
                    }
                }
            });
        });

        let hash = details.hash.clone();
        if close {
            self.close_details();
        }
        if let Some((files, index)) = open_file {
            self.open_readonly_in_list(files, index, hash.clone());
        }
        if let Some(repo) = self.selected().cloned() {
            if new_branch {
                self.dialog = Some(crate::ui::dialogs::Dialog::NewBranch {
                    repo: repo.clone(),
                    start: hash.clone(),
                    name: String::new(),
                    switch: true,
                });
            }
            if new_tag {
                self.dialog = Some(crate::ui::dialogs::Dialog::NewTag {
                    repo: repo.clone(),
                    hash: hash.clone(),
                    name: String::new(),
                    message: String::new(),
                });
            }
            if cherry_pick {
                self.dialog = Some(crate::ui::dialogs::Dialog::confirm(
                    repo.clone(),
                    crate::ui::jobs::Op::CherryPick(hash.clone()),
                ));
            }
            if revert {
                self.dialog = Some(crate::ui::dialogs::Dialog::confirm(
                    repo,
                    crate::ui::jobs::Op::Revert(hash.clone()),
                ));
            }
        }
        if let Some(path) = history {
            self.open_history(path);
        }
        if let Some(path) = blame {
            self.open_blame(path, Some(hash));
        }
    }
}

fn selectable(ui: &mut egui::Ui, text: RichText) {
    ui.add(egui::Label::new(text).wrap().selectable(true));
}
