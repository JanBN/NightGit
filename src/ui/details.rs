//! Bottom panel with the selected commit: message, metadata and changed files.
use crate::app::App;
use crate::azure::{self, FileVersion};
use crate::model::{ChangeKind, CommitSignature, FileChange, SignatureKind};
use crate::theme::Palette;
use crate::ui::fonts::semibold;
use crate::ui::nav::OverlayKind;
use crate::ui::widgets::{self, Icon};
use egui::{RichText, Sense, vec2};

pub struct Details {
    pub hash: String,
    pub files: Option<Result<Vec<FileChange>, String>>,
    pub message: Option<String>,
    pub signature: Option<CommitSignature>,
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
        let mut reveal = None;
        let mut new_branch = false;
        let mut new_tag = false;
        let mut cherry_pick = false;
        let mut revert = false;
        let mut open_az_url: Option<String> = None;
        let az_repo = self.view.azure_repo.as_ref().map(|(_, a)| a.clone());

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
                                    let (av_rect, _) =
                                        ui.allocate_exact_size(vec2(18.0, 18.0), Sense::hover());
                                    self.avatars.draw(
                                        ui.painter(),
                                        ui.ctx(),
                                        &c.author,
                                        &c.email,
                                        av_rect.center(),
                                        8.5,
                                    );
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
                                if let Some(sig) = &details.signature
                                    && sig.kind.is_signed()
                                {
                                    let col = match sig.kind {
                                        SignatureKind::Good => p.added,
                                        SignatureKind::Unknown | SignatureKind::Expired => {
                                            p.modified
                                        }
                                        SignatureKind::Bad
                                        | SignatureKind::Revoked
                                        | SignatureKind::Error => p.deleted,
                                        SignatureKind::None => p.text_dim,
                                    };
                                    let fmt = if sig.format.is_empty() {
                                        String::new()
                                    } else {
                                        format!(" ({})", sig.format.to_ascii_uppercase())
                                    };
                                    let badge_text = format!("{}{}", sig.kind.label(), fmt);
                                    let tip = format!(
                                        "Signer: {}\nKey: {}\nFormat: {}",
                                        if sig.signer.is_empty() { "—" } else { &sig.signer },
                                        if sig.key_id.is_empty() {
                                            &sig.fingerprint
                                        } else {
                                            &sig.key_id
                                        },
                                        if sig.format.is_empty() { "unknown" } else { &sig.format }
                                    );
                                    ui.label(RichText::new(badge_text).small().color(col))
                                        .on_hover_text(tip);
                                }
                                let copy_id = ui.scope_id().with(("copied-hash", &details.hash));
                                let copied_at: Option<f64> = ui.data(|d| d.get_temp(copy_id));
                                let just_copied = copied_at.is_some_and(|t| ui.input(|i| i.time) - t < 1.5);
                                let copy_label = if just_copied { "Copied ✓" } else { "Copy hash" };
                                if ui.small_button(copy_label).clicked() {
                                    ui.ctx().copy_text(details.hash.clone());
                                    let now = ui.input(|i| i.time);
                                    ui.data_mut(|d| d.insert_temp(copy_id, now));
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
                                if let Some(az) = &az_repo {
                                    if ui.small_button("Azure ↗").on_hover_text("Open commit in Azure DevOps").clicked() {
                                        open_az_url = Some(az.commit_url(&details.hash));
                                    }
                                    if ui.small_button("Copy link").clicked() {
                                        ui.ctx().copy_text(az.commit_url(&details.hash));
                                    }
                                }
                            });
                            if let Some(az) = &az_repo {
                                let wi_ids = azure::extract_work_item_ids(message);
                                if !wi_ids.is_empty() {
                                    ui.add_space(4.0);
                                    ui.horizontal_wrapped(|ui| {
                                        ui.label(RichText::new("Work items:").small().color(p.text_dim));
                                        for id in wi_ids {
                                            let label = if let Some(wi) = self.view.azure_work_item_cache.get(&id) {
                                                format!("#{id} · {} ↗", wi.title)
                                            } else {
                                                format!("#{id} ↗")
                                            };
                                            let mut btn = ui.small_button(RichText::new(label).color(p.accent));
                                            if let Some(wi) = self.view.azure_work_item_cache.get(&id) {
                                                btn = btn.on_hover_text(format!("[{} · {}] {}", wi.work_item_type, wi.state, wi.title));
                                            }
                                            if btn.clicked() {
                                                open_az_url = Some(az.work_item_url(id));
                                            }
                                        }
                                    });
                                }
                            }
                            if !body.trim().is_empty() {
                                ui.add_space(6.0);
                                selectable(ui, RichText::new(body.trim()));
                            }
                        });
                },
            );
            ui.separator();
            ui.vertical(|ui| {
                let mut filter = self.view.details_filter.clone();
                let mut tree_mode = self.view.details_tree;
                ui.horizontal(|ui| {
                    let count = match &details.files {
                        Some(Ok(f)) => format!("{} file(s)", f.len()),
                        _ => "Changed files".into(),
                    };
                    ui.label(RichText::new(count).font(semibold(12.5)).color(p.text_dim));
                    let filter_w = (ui.available_width() - 90.0).clamp(60.0, 200.0);
                    ui.add(
                        egui::TextEdit::singleline(&mut filter)
                            .hint_text("Filter…")
                            .desired_width(filter_w),
                    );
                    if !filter.is_empty() && widgets::icon_button(ui, Icon::Close, "Clear filter").clicked() {
                        filter.clear();
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        close = widgets::icon_button(ui, Icon::Close, "Close (Esc)").clicked();
                        let (t_icon, t_tip) = if tree_mode {
                            (Icon::List, "View as flat list")
                        } else {
                            (Icon::Tree, "View as folder tree")
                        };
                        if widgets::icon_button(ui, t_icon, t_tip).clicked() {
                            tree_mode = !tree_mode;
                        }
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
                        let needle = filter.trim().to_lowercase();
                        let mut filtered: Vec<(usize, &FileChange)> = files
                            .iter()
                            .enumerate()
                            .filter(|(_, f)| {
                                needle.is_empty()
                                    || f.path.to_lowercase().contains(&needle)
                                    || f.old_path
                                        .as_ref()
                                        .is_some_and(|o| o.to_lowercase().contains(&needle))
                            })
                            .collect();
                        if tree_mode {
                            filtered.sort_by(|(_, a), (_, b)| {
                                let da = a.path.rsplit_once('/').map_or("", |(d, _)| d);
                                let db = b.path.rsplit_once('/').map_or("", |(d, _)| d);
                                da.to_lowercase()
                                    .cmp(&db.to_lowercase())
                                    .then_with(|| a.path.to_lowercase().cmp(&b.path.to_lowercase()))
                            });
                        }
                        enum DetailRow<'a> {
                            Folder(String),
                            File(usize, &'a FileChange, f32),
                        }
                        let mut rows: Vec<DetailRow<'_>> = Vec::new();
                        if tree_mode {
                            let mut last_dir = String::new();
                            for (orig_idx, file) in filtered {
                                let dir = file.path.rsplit_once('/').map_or("", |(d, _)| d);
                                if !dir.is_empty() && dir != last_dir {
                                    rows.push(DetailRow::Folder(dir.to_string()));
                                    last_dir = dir.to_string();
                                }
                                let indent = if dir.is_empty() { 0.0 } else { 14.0 };
                                rows.push(DetailRow::File(orig_idx, file, indent));
                            }
                        } else {
                            for (orig_idx, file) in filtered {
                                rows.push(DetailRow::File(orig_idx, file, 0.0));
                            }
                        }

                        egui::ScrollArea::vertical()
                            .id_salt(("details-files", &details.hash))
                            .auto_shrink([false, false])
                            .show_rows(ui, 24.0, rows.len(), |ui, range| {
                                for row_idx in range {
                                    match &rows[row_idx] {
                                        DetailRow::Folder(dir) => {
                                            let (rect, response) = ui.allocate_exact_size(
                                                vec2(ui.available_width(), 24.0),
                                                Sense::click(),
                                            );
                                            widgets::paint_icon(
                                                ui.painter(),
                                                egui::Rect::from_center_size(
                                                    egui::pos2(rect.left() + 10.0, rect.center().y),
                                                    vec2(13.0, 13.0),
                                                ),
                                                Icon::Folder,
                                                p.text_dim,
                                            );
                                            ui.painter().text(
                                                egui::pos2(rect.left() + 22.0, rect.center().y),
                                                egui::Align2::LEFT_CENTER,
                                                dir,
                                                semibold(12.0),
                                                p.text_dim,
                                            );
                                            response.context_menu(|ui| {
                                                if ui.button("Copy path").clicked() {
                                                    ui.ctx().copy_text((*dir).to_owned());
                                                    ui.close();
                                                }
                                                if ui.button("Reveal in File Explorer").clicked() {
                                                    reveal = Some((*dir).to_owned());
                                                    ui.close();
                                                }
                                            });
                                        }
                                        DetailRow::File(orig_idx, file, indent) => {
                                            let idx = *orig_idx;
                                            let file = *file;
                                            let (rect, response) = ui.allocate_exact_size(
                                                vec2(ui.available_width(), 24.0),
                                                Sense::click(),
                                            );
                                            if open == Some(&file.path) {
                                                ui.painter().rect_filled(rect, 5.0, p.selected);
                                            } else if response.hovered() {
                                                ui.painter().rect_filled(rect, 5.0, p.hover);
                                            }
                                            widgets::file_row(ui, rect, file, *indent);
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
                                                if ui.button("Reveal in File Explorer").clicked() {
                                                    reveal = Some(file.path.clone());
                                                    ui.close();
                                                }
                                                if let Some(az) = &az_repo {
                                                    if ui.button("Open on Azure DevOps ↗").clicked() {
                                                        open_az_url = Some(az.file_url(
                                                            &file.path,
                                                            FileVersion::Commit(&details.hash),
                                                            None,
                                                        ));
                                                        ui.close();
                                                    }
                                                }
                                            });
                                        }
                                    }
                                }
                            });
                    }
                }
                self.view.details_filter = filter;
                self.view.details_tree = tree_mode;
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
                    repo.clone(),
                    crate::ui::jobs::Op::Revert(hash.clone()),
                ));
            }
            if let Some(path) = reveal {
                self.jobs.reveal_in_explorer(repo.join(path));
            }
        }
        if let Some(path) = history {
            self.open_history(path);
        }
        if let Some(path) = blame {
            self.open_blame(path, Some(hash));
        }
        if let Some(url) = open_az_url {
            self.open_azure_url(&url);
        }
    }
}

fn selectable(ui: &mut egui::Ui, text: RichText) {
    ui.add(egui::Label::new(text).wrap().selectable(true));
}
