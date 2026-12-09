//! Bottom panel with the selected commit: message, metadata and changed files.
use crate::ui::widgets::Pointer as _;
use crate::theme::{Radius, Space, TextSize};
use crate::app::App;
use crate::azure::{self, FileVersion};
use crate::github::{self, FileVersion as GhFileVersion};
use crate::model::{ChangeKind, CommitSignature, FileChange, SignatureKind};
use crate::theme::Palette;
use crate::ui::fonts::semibold;
use crate::ui::nav::OverlayKind;
use crate::ui::widgets::{self, Icon};
use egui::{Align2, FontId, RichText, Sense, Stroke, pos2, vec2};
use std::collections::{BTreeMap, HashSet};

pub struct Details {
    pub hash: String,
    pub files: Option<Result<Vec<FileChange>, String>>,
    pub message: Option<String>,
    pub signature: Option<CommitSignature>,
}

impl App {
    pub(crate) fn details_ui(&mut self, ui: &mut egui::Ui) {
        let open_kind = self.active_overlay_kind().cloned();
        let Some(details) = &self.view.details else { return };
        let p = Palette::of(ui);
        let commit = self.view.commits.iter().find(|c| c.hash == details.hash);
        let mut close = false;
        let mut open_file: Option<(Vec<FileChange>, usize, bool)> = None;
        let mut history = None;
        let mut blame = None;
        let mut reveal = None;
        let mut new_branch = false;
        let mut new_tag = false;
        let mut cherry_pick = false;
        let mut revert = false;
        let mut open_az_url: Option<String> = None;
        let az_repo = self.view.azure_repo.as_ref().map(|(_, a)| a.clone());
        let mut open_gh_url: Option<String> = None;
        let gh_repo = self.view.github_repo.as_ref().map(|(_, g)| g.clone());

        let avail_w = ui.available_width();
        let height = ui.available_height();
        let splitter_w = 8.0;
        let min_left = 220.0_f32;
        let min_right = 240.0_f32;
        let max_left =
            (avail_w - splitter_w - 2.0 * ui.spacing().item_spacing.x - min_right).max(min_left);
        let default_width = (avail_w * 0.44).clamp(260.0, 560.0);
        let left_width = self
            .settings
            .details_split_width
            .unwrap_or(default_width)
            .clamp(min_left, max_left);
        let mut next_split = self.settings.details_split_width;
        let mut save_split = false;

        let mut filter = self.view.details_filter.clone();
        let tree_mode = self.settings.details_tree;
        let mut next_tree = None;
        let mut toggle_folder: Option<String> = None;

        ui.horizontal_top(|ui| {
            // Left pane: changed files (primary focus).
            ui.allocate_ui_with_layout(
                vec2(left_width, height),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    ui.set_min_size(vec2(left_width, height));
                    ui.horizontal(|ui| {
                        let count = match &details.files {
                            Some(Ok(f)) => format!("{} file(s)", f.len()),
                            _ => "Changed files".into(),
                        };
                        ui.label(RichText::new(count).font(semibold(TextSize::SM)).color(p.text_dim));
                        let filter_w = (ui.available_width() - 62.0).clamp(60.0, 220.0);
                        let filter_resp = ui.add(
                            egui::TextEdit::singleline(&mut filter)
                                .hint_text("Filter…")
                                .desired_width(filter_w),
                        );
                        widgets::active_filter_border(ui, &filter_resp, !filter.trim().is_empty());
                        if !filter.is_empty()
                            && widgets::icon_button(ui, Icon::Close, "Clear filter").clicked()
                        {
                            filter.clear();
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let (t_icon, t_tip) = if tree_mode {
                                (Icon::List, "View as flat list")
                            } else {
                                (Icon::Tree, "View as folder tree")
                            };
                            if widgets::icon_button(ui, t_icon, t_tip).clicked() {
                                next_tree = Some(!tree_mode);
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
                            let open = match &open_kind {
                                Some(OverlayKind::CommitFile { hash, path })
                                    if *hash == details.hash =>
                                {
                                    Some(path.clone())
                                }
                                _ => None,
                            };
                            let needle = filter.trim().to_lowercase();
                            let filtered: Vec<(usize, &FileChange)> = files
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

                            let mut rows: Vec<DetailRow<'_>> = Vec::new();
                            if tree_mode {
                                let members: Vec<usize> =
                                    (0..filtered.len()).collect();
                                build_detail_tree(
                                    &mut rows,
                                    &self.view.details_folded,
                                    &filtered,
                                    &members,
                                    0,
                                    0,
                                );
                            } else {
                                for (orig_idx, file) in &filtered {
                                    rows.push(DetailRow::File(*orig_idx, *file, 0));
                                }
                            }

                            egui::ScrollArea::vertical()
                                .id_salt(("details-files", &details.hash))
                                .auto_shrink([false, false])
                                .show_rows(ui, 24.0, rows.len(), |ui, range| {
                                    for row_idx in range {
                                        match &rows[row_idx] {
                                            DetailRow::Folder { dir, label, depth, open: folder_open } => {
                                                let (rect, response) = ui.allocate_exact_size(
                                                    vec2(ui.available_width(), 24.0),
                                                    Sense::click(),
                                                );
                                                let response = response.pointer();
                                                if response.hovered() {
                                                    ui.painter().rect_filled(rect, Radius::MD, p.hover);
                                                }
                                                let indent = rect.left() + 4.0 + *depth as f32 * 14.0;
                                                let y = rect.center().y;
                                                let chev = if *folder_open {
                                                    Icon::ChevronDown
                                                } else {
                                                    Icon::ChevronRight
                                                };
                                                widgets::paint_icon(
                                                    ui.painter(),
                                                    egui::Rect::from_center_size(
                                                        pos2(indent + 6.0, y),
                                                        vec2(12.0, 12.0),
                                                    ),
                                                    chev,
                                                    p.text_dim,
                                                );
                                                widgets::paint_icon(
                                                    ui.painter(),
                                                    egui::Rect::from_center_size(
                                                        pos2(indent + 21.0, y),
                                                        vec2(15.0, 15.0),
                                                    ),
                                                    Icon::Folder,
                                                    p.text_dim,
                                                );
                                                widgets::text_line(
                                                    ui.painter(),
                                                    pos2(indent + 32.0, y),
                                                    (rect.right() - indent - 40.0).max(20.0),
                                                    &[(label.as_str(), FontId::proportional(TextSize::MD), p.text)],
                                                );
                                                if response.clicked() {
                                                    toggle_folder = Some(dir.clone());
                                                }
                                                response.context_menu(|ui| {
                                                    if ui.button("Copy path").clicked() {
                                                        ui.ctx().copy_text(dir.clone());
                                                        ui.close();
                                                    }
                                                    if ui.button("Reveal in File Explorer").clicked() {
                                                        reveal = Some(dir.clone());
                                                        ui.close();
                                                    }
                                                });
                                            }
                                            DetailRow::File(orig_idx, file, depth) => {
                                                let idx = *orig_idx;
                                                let file = *file;
                                                let (rect, response) = ui.allocate_exact_size(
                                                    vec2(ui.available_width(), 24.0),
                                                    Sense::click(),
                                                );
                                                let response = response.pointer();
                                                if open.as_ref() == Some(&file.path) {
                                                    ui.painter().rect_filled(rect, Radius::MD, p.selected);
                                                } else if response.hovered() {
                                                    ui.painter().rect_filled(rect, Radius::MD, p.hover);
                                                }
                                                if tree_mode {
                                                    paint_tree_file(ui, rect, file, *depth, &p);
                                                } else {
                                                    widgets::file_row(ui, rect, file, 0.0);
                                                }
                                                let tip = match &file.old_path {
                                                    Some(old) => format!("{old} → {}", file.path),
                                                    None => file.path.clone(),
                                                };
                                                let tip = format!(
                                                    "{tip}\nDouble-click, Ctrl+Click or Middle-click to open in new tab"
                                                );
                                                let response = response.on_hover_text(tip);
                                                let cmd = ui.input(|i| i.modifiers.command);
                                                if response.middle_clicked() || response.double_clicked() {
                                                    open_file = Some((files.clone(), idx, true));
                                                } else if response.clicked() {
                                                    open_file = Some((files.clone(), idx, cmd));
                                                }
                                                response.context_menu(|ui| {
                                                    if ui.button("Open diff").clicked() {
                                                        open_file = Some((files.clone(), idx, false));
                                                        ui.close();
                                                    }
                                                    if ui.button("Open diff in new tab").clicked() {
                                                        open_file = Some((files.clone(), idx, true));
                                                        ui.close();
                                                    }
                                                    if ui.button("File history").clicked() {
                                                        history = Some(file.path.clone());
                                                        ui.close();
                                                    }
                                                    let exists = file.kind != ChangeKind::Deleted;
                                                    let button =
                                                        egui::Button::new("Blame at this commit");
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
                                                    if let Some(az) = &az_repo
                                                        && widgets::external_button(ui, "Open on Azure DevOps").clicked()
                                                    {
                                                        open_az_url = Some(az.file_url(
                                                            &file.path,
                                                            FileVersion::Commit(&details.hash),
                                                            None,
                                                        ));
                                                        ui.close();
                                                    }
                                                    if let Some(gh) = &gh_repo
                                                        && widgets::external_button(ui, "Open on GitHub").clicked()
                                                    {
                                                        open_gh_url = Some(gh.file_url(
                                                            &file.path,
                                                            GhFileVersion::Commit(&details.hash),
                                                            None,
                                                        ));
                                                        ui.close();
                                                    }
                                                });
                                            }
                                        }
                                    }
                                });
                        }
                    }
                },
            );

            // Resizable splitter between files and commit info.
            let (split_rect, split_resp) =
                ui.allocate_exact_size(vec2(splitter_w, height), Sense::click_and_drag());
            let active = split_resp.hovered() || split_resp.dragged();
            if active {
                ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
            }
            let stroke = if active {
                Stroke::new(2.0, p.accent)
            } else {
                Stroke::new(1.0, p.border)
            };
            ui.painter().vline(split_rect.center().x, split_rect.y_range(), stroke);
            if split_resp.double_clicked() {
                next_split = None;
                save_split = true;
            } else {
                let dx = split_resp.drag_delta().x;
                if dx != 0.0 {
                    next_split = Some((left_width + dx).clamp(min_left, max_left));
                }
                if split_resp.drag_stopped() {
                    save_split = true;
                }
            }

            // Right pane: commit message, metadata, actions and body.
            ui.vertical(|ui| {
                let message = details
                    .message
                    .as_deref()
                    .or(commit.map(|c| c.subject.as_str()))
                    .unwrap_or("")
                    .trim();
                let (subject, body) = message.split_once('\n').unwrap_or((message, ""));
                ui.horizontal(|ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::TOP), |ui| {
                        close = widgets::icon_button(ui, Icon::Close, "Close (Esc)").clicked();
                        ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                            selectable(ui, RichText::new(subject).font(semibold(TextSize::LG)));
                        });
                    });
                });
                ui.add_space(Space::XS);
                egui::ScrollArea::vertical()
                    .id_salt(("details-message", &details.hash))
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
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
                        ui.horizontal_wrapped(|ui| {
                            let short = details.hash.get(..10).unwrap_or(&details.hash);
                            ui.label(RichText::new(short).monospace().color(p.text_dim));
                            if let Some(sig) = &details.signature
                                && sig.kind.is_signed()
                            {
                                let col = match sig.kind {
                                    SignatureKind::Good => p.added,
                                    SignatureKind::Unknown | SignatureKind::Expired => p.modified,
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
                            crate::ui::widgets::ghost(ui);
                            let copy_id = ui.scope_id().with(("copied-hash", &details.hash));
                            let copied_at: Option<f64> = ui.data(|d| d.get_temp(copy_id));
                            let just_copied =
                                copied_at.is_some_and(|t| ui.input(|i| i.time) - t < 1.5);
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
                                if crate::ui::widgets::external_small(ui, "Azure")
                                    .on_hover_text("Open commit in Azure DevOps")
                                    .clicked()
                                {
                                    open_az_url = Some(az.commit_url(&details.hash));
                                }
                                if ui.small_button("Copy link").clicked() {
                                    ui.ctx().copy_text(az.commit_url(&details.hash));
                                }
                            }
                            if let Some(gh) = &gh_repo {
                                if crate::ui::widgets::external_small(ui, "GitHub")
                                    .on_hover_text("Open commit on GitHub")
                                    .clicked()
                                {
                                    open_gh_url = Some(gh.commit_url(&details.hash));
                                }
                                if ui.small_button("Copy GH link").clicked() {
                                    ui.ctx().copy_text(gh.commit_url(&details.hash));
                                }
                            }
                        });
                        if let Some(az) = &az_repo {
                            let wi_ids = azure::extract_work_item_ids(message);
                            if !wi_ids.is_empty() {
                                ui.add_space(Space::XS);
                                ui.horizontal_wrapped(|ui| {
                                    ui.label(
                                        RichText::new("Work items:").small().color(p.text_dim),
                                    );
                                    for id in wi_ids {
                                        let label = if let Some(wi) =
                                            self.view.azure_work_item_cache.get(&id)
                                        {
                                            format!("#{id} · {}", wi.title)
                                        } else {
                                            format!("#{id}")
                                        };
                                        let mut btn =
                                            crate::ui::widgets::external_small(ui, RichText::new(label).color(p.accent));
                                        if let Some(wi) = self.view.azure_work_item_cache.get(&id) {
                                            btn = btn.on_hover_text(format!(
                                                "[{} · {}] {}",
                                                wi.work_item_type, wi.state, wi.title
                                            ));
                                        }
                                        if btn.clicked() {
                                            open_az_url = Some(az.work_item_url(id));
                                        }
                                    }
                                });
                            }
                        }
                        if let Some(gh) = &gh_repo {
                            let issue_ids = github::extract_issue_ids(message);
                            if !issue_ids.is_empty() {
                                ui.add_space(Space::XS);
                                ui.horizontal_wrapped(|ui| {
                                    ui.label(
                                        RichText::new("GitHub:").small().color(p.text_dim),
                                    );
                                    for id in issue_ids {
                                        let label = if let Some(issue) =
                                            self.view.github_issue_cache.get(&id)
                                        {
                                            format!("#{id} · {}", issue.title)
                                        } else {
                                            format!("#{id}")
                                        };
                                        let mut btn =
                                            crate::ui::widgets::external_small(ui, RichText::new(label).color(p.accent));
                                        if let Some(issue) = self.view.github_issue_cache.get(&id) {
                                            let kind = if issue.is_pull_request { "PR" } else { "Issue" };
                                            btn = btn.on_hover_text(format!(
                                                "[{kind} · {}] {}",
                                                issue.state, issue.title
                                            ));
                                        }
                                        if btn.clicked() {
                                            open_gh_url = Some(gh.issue_url(id));
                                        }
                                    }
                                });
                            }
                        }
                        if !body.trim().is_empty() {
                            ui.add_space(Space::SM);
                            selectable(ui, RichText::new(body.trim()));
                        }
                    });
            });
        });

        let hash = details.hash.clone();
        self.view.details_filter = filter;
        if let Some(dir) = toggle_folder
            && !self.view.details_folded.remove(&dir)
        {
            self.view.details_folded.insert(dir);
        }
        if let Some(tree) = next_tree {
            self.settings.set_details_tree(tree);
        }
        if save_split {
            self.settings.set_details_split_width(next_split);
        } else {
            self.settings.details_split_width = next_split;
        }
        if close {
            self.close_details();
        }
        if let Some((files, index, force_new_tab)) = open_file {
            self.open_readonly_in_list_in_tab(files, index, hash.clone(), force_new_tab);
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
        if let Some(url) = open_gh_url {
            self.open_github_url(&url);
        }
    }
}

pub(crate) enum DetailRow<'a> {
    Folder { dir: String, label: String, depth: usize, open: bool },
    File(usize, &'a FileChange, usize),
}

/// Folders first, then files, both by name. Chains of single folders become one node.
pub(crate) fn build_detail_tree<'a>(
    rows: &mut Vec<DetailRow<'a>>,
    folded: &HashSet<String>,
    files: &[(usize, &'a FileChange)],
    members: &[usize],
    prefix: usize,
    depth: usize,
) {
    let mut folders: BTreeMap<(String, &str), Vec<usize>> = BTreeMap::new();
    let mut leaves: Vec<(String, usize)> = Vec::new();
    for &i in members {
        let rest = &files[i].1.path.trim_end_matches('/')[prefix..];
        match rest.split_once('/') {
            Some((folder, _)) => {
                folders.entry((folder.to_lowercase(), folder)).or_default().push(i);
            }
            None => leaves.push((rest.to_lowercase(), i)),
        }
    }
    for ((_, name), below) in folders {
        let mut end = prefix + name.len();
        loop {
            let mut next = None;
            let single = below.iter().all(|&i| {
                let path = files[i].1.path.trim_end_matches('/');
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
        let dir = files[below[0]].1.path[..end].to_owned();
        let open = !folded.contains(&dir);
        let label = dir[prefix..].replace('/', "\\");
        rows.push(DetailRow::Folder { dir, label, depth, open });
        if open {
            build_detail_tree(rows, folded, files, &below, end + 1, depth + 1);
        }
    }
    leaves.sort_by(|a, b| a.0.cmp(&b.0));
    for (_, i) in leaves {
        let (orig_idx, file) = files[i];
        rows.push(DetailRow::File(orig_idx, file, depth));
    }
}

pub(crate) fn paint_tree_file(
    ui: &egui::Ui,
    rect: egui::Rect,
    file: &FileChange,
    depth: usize,
    p: &Palette,
) {
    let y = rect.center().y;
    let (_, name) = widgets::split_path(&file.path);
    ui.painter().text(
        pos2(rect.right() - 12.0, y),
        Align2::CENTER_CENTER,
        file.kind.letter(),
        semibold(TextSize::SM),
        widgets::kind_color(p, file.kind),
    );
    let deleted = file.kind == ChangeKind::Deleted;
    let left = rect.left() + 22.0 + depth as f32 * 14.0;
    let width = (rect.right() - left - 24.0).max(20.0);
    let color = if deleted { p.text_dim } else { p.text };
    let galley = ui.painter().layout_job(widgets::elided(
        width,
        &[(name, FontId::proportional(TextSize::MD), color)],
    ));
    let size = galley.size();
    ui.painter().galley(pos2(left, y - size.y / 2.0), galley, p.text);
    if deleted {
        ui.painter().line_segment(
            [pos2(left, y), pos2(left + size.x.min(width), y)],
            Stroke::new(1.0, p.text_dim),
        );
    }
}

fn selectable(ui: &mut egui::Ui, text: RichText) {
    ui.add(egui::Label::new(text).wrap().selectable(true));
}
