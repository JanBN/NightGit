//! Commits page (`Page::Commits`): the history split vertically into three panes —
//! the commits, the files of the selected commit, and the diff of the selected file.
use crate::app::App;
use crate::graph::GraphAction;
use crate::model::FileChange;
use crate::theme::{Palette, Radius, Space, TextSize};
use crate::ui::details::{DetailRow, build_detail_tree, paint_tree_file};
use crate::ui::features::{DiffTool, Feature, FeatureEvent};
use crate::ui::fonts::semibold;
use crate::ui::nav::OverlayKind;
use crate::ui::toasts::ToastKind;
use crate::ui::widgets::{self, Icon, Pointer as _};
use crate::git::DiffSource;
use egui::{FontId, Key, Modifiers, Sense, Stroke, pos2, vec2};

/// The diff shown in the right pane.
pub struct CommitsDiff {
    pub hash: String,
    pub path: String,
    tool: DiffTool,
}

impl App {
    fn select_commit_in_list(&mut self, ctx: &egui::Context, hash: String) {
        self.view.commits_diff = None;
        self.graph_action(ctx, GraphAction::SelectCommit(hash));
    }

    fn show_commit_file(&mut self, hash: &str, file: FileChange) {
        let Some(repo) = self.selected().cloned() else { return };
        let path = file.path.clone();
        let tool =
            DiffTool::readonly(repo, file, DiffSource::Commit(hash.to_owned()), &self.ctx).embedded();
        self.view.commits_diff = Some(CommitsDiff { hash: hash.to_owned(), path, tool });
    }

    pub(crate) fn commits_ui(&mut self, ui: &mut egui::Ui) {
        let p = Palette::of(ui);
        let ctx = ui.ctx().clone();

        // Up / Down walk the commit list.
        if !self.typing && !egui::Popup::is_any_open(&ctx) {
            let up = ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::ArrowUp));
            let down = ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::ArrowDown));
            if up || down {
                let cur = self
                    .view
                    .details
                    .as_ref()
                    .and_then(|d| self.view.commits.iter().position(|c| c.hash == d.hash));
                let next = match cur {
                    Some(i) if up => i.checked_sub(1),
                    Some(i) => Some(i + 1),
                    None => Some(0),
                };
                if let Some(c) = next.and_then(|i| self.view.commits.get(i)) {
                    let hash = c.hash.clone();
                    self.view.commits_scroll_to = true;
                    self.select_commit_in_list(&ctx, hash);
                }
            }
        }

        // Open the first file of a freshly selected commit.
        if self.view.commits_diff.is_none()
            && let Some(d) = &self.view.details
            && let Some(Ok(files)) = &d.files
            && let Some(first) = files.first()
        {
            let (hash, first) = (d.hash.clone(), first.clone());
            self.show_commit_file(&hash, first);
        }

        egui::Panel::left("commits-list")
            .resizable(true)
            .default_size(380.0)
            .size_range(240.0..=700.0)
            .frame(egui::Frame::new().fill(p.panel_bg).inner_margin(6))
            .show(ui, |ui| self.commit_list_ui(ui));

        egui::Panel::left("commits-files")
            .resizable(true)
            .default_size(320.0)
            .size_range(200.0..=640.0)
            .frame(egui::Frame::new().fill(p.panel_bg).inner_margin(6))
            .show(ui, |ui| self.commit_files_ui(ui));

        let mut event = FeatureEvent::None;
        egui::CentralPanel::no_frame().show(ui, |ui| {
            ui.painter().rect_filled(ui.available_rect_before_wrap(), 0.0, p.bg);
            match &mut self.view.commits_diff {
                Some(d) => {
                    // A fresh id per file keeps scroll positions apart.
                    ui.push_id((&d.hash, &d.path), |ui| event = d.tool.show(ui));
                }
                None => {
                    let text = if self.view.details.is_some() {
                        "Select a file to see its changes."
                    } else {
                        "Select a commit."
                    };
                    widgets::empty_state(ui, "Nothing to show", text);
                }
            }
        });
        match event {
            FeatureEvent::None | FeatureEvent::Changed => {}
            FeatureEvent::Close => self.view.commits_diff = None,
            FeatureEvent::Toast { error, text } => {
                let kind = if error { ToastKind::Error } else { ToastKind::Success };
                let (title, body) = text.split_once('\n').unwrap_or((&text, ""));
                self.toasts.push(kind, title, body);
            }
            FeatureEvent::Open(view) => self.open_boxed_overlay(OverlayKind::Other, view),
        }
    }

    fn commit_list_ui(&mut self, ui: &mut egui::Ui) {
        let p = Palette::of(ui);
        let ctx = ui.ctx().clone();
        if !self.view.log_loaded {
            ui.centered_and_justified(|ui| ui.spinner());
            return;
        }
        if let Some(error) = &self.view.log_error {
            widgets::empty_state(ui, "Could not read the history", error);
            return;
        }
        let selected = self.view.details.as_ref().map(|d| d.hash.as_str());
        let more = self.view.commits.len() >= self.view.log_options.max_count;
        let rows = self.view.commits.len() + more as usize;
        let row_h = crate::theme::metrics(ui).commit_row_h;
        let mut area = egui::ScrollArea::vertical().auto_shrink([false, false]);
        if self.view.commits_scroll_to
            && let Some(i) = selected.and_then(|h| self.view.commits.iter().position(|c| c.hash == h))
        {
            let top = i as f32 * row_h;
            let h = ui.available_height();
            let cur = self.view.commits_offset;
            if top < cur {
                area = area.vertical_scroll_offset(top);
            } else if top + row_h > cur + h {
                area = area.vertical_scroll_offset(top + row_h - h);
            }
        }
        self.view.commits_scroll_to = false;
        let mut pick = None;
        let mut load_more = false;
        let out = area.show_rows(ui, row_h, rows, |ui, range| {
            for i in range {
                let (rect, response) =
                    ui.allocate_exact_size(vec2(ui.available_width(), row_h), Sense::click());
                let response = response.pointer();
                let Some(c) = self.view.commits.get(i) else {
                    ui.painter().text(
                        rect.center(),
                        egui::Align2::CENTER_CENTER,
                        "Load older commits",
                        FontId::proportional(TextSize::SM),
                        p.accent,
                    );
                    load_more |= response.clicked() || ui.is_rect_visible(rect);
                    continue;
                };
                if selected == Some(c.hash.as_str()) {
                    ui.painter().rect_filled(rect, Radius::MD, p.selected);
                } else if response.hovered() {
                    ui.painter().rect_filled(rect, Radius::MD, p.hover);
                }
                let top_y = rect.top() + (rect.height() * 0.32).clamp(11.0, 15.0);
                let bot_y = rect.bottom() - (rect.height() * 0.28).clamp(10.0, 14.0);
                widgets::text_line(
                    ui.painter(),
                    pos2(rect.left() + 10.0, top_y),
                    rect.width() - 20.0,
                    &[(&c.subject, FontId::proportional(TextSize::MD), p.text)],
                );
                let meta = format!("{}  ·  {}  ·  {}", &c.hash[..c.hash.len().min(8)], c.author, c.date);
                widgets::text_line(
                    ui.painter(),
                    pos2(rect.left() + 10.0, bot_y),
                    rect.width() - 20.0,
                    &[(&meta, FontId::proportional(TextSize::XS), p.text_dim)],
                );
                if response.clicked() {
                    pick = Some(c.hash.clone());
                }
            }
        });
        self.view.commits_offset = out.state.offset().y;
        if let Some(hash) = pick {
            self.select_commit_in_list(&ctx, hash);
        }
        if load_more {
            self.graph_action(&ctx, GraphAction::LoadMore);
        }
    }

    fn commit_files_ui(&mut self, ui: &mut egui::Ui) {
        let p = Palette::of(ui);
        let Some(details) = &self.view.details else {
            widgets::empty_state(ui, "No commit selected", "Pick a commit on the left.");
            return;
        };
        let hash = details.hash.clone();
        let commit = self.view.commits.iter().find(|c| c.hash == hash).cloned();
        let message = details
            .message
            .clone()
            .or_else(|| commit.as_ref().map(|c| c.subject.clone()))
            .unwrap_or_default();
        let message = message.trim().to_owned();
        let (subject, body) = message.split_once('\n').unwrap_or((&message, ""));
        let files_state = details.files.clone();

        let mut copy_hash = false;
        let mut new_branch = false;
        let mut new_tag = false;
        let mut cherry_pick = false;
        let mut revert = false;

        // Commit header.
        ui.add(
            egui::Label::new(egui::RichText::new(subject).font(semibold(TextSize::LG)).color(p.text))
                .wrap()
                .selectable(true),
        );
        if let Some(c) = &commit {
            ui.add_space(Space::XS);
            ui.horizontal(|ui| {
                let (av, _) = ui.allocate_exact_size(vec2(18.0, 18.0), Sense::hover());
                self.avatars.draw(ui.painter(), ui.ctx(), &c.author, &c.email, av.center(), 8.5);
                ui.label(egui::RichText::new(&c.author).color(p.text));
            });
            ui.label(
                egui::RichText::new(format!(
                    "{}  ·  {}",
                    c.date,
                    &c.hash[..c.hash.len().min(10)]
                ))
                .small()
                .color(p.text_dim),
            );
        }
        ui.add_space(Space::XS);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
            copy_hash = ui.small_button("Copy hash").clicked();
            new_branch = ui.small_button("Branch…").clicked();
            new_tag = ui.small_button("Tag…").clicked();
            cherry_pick = ui.small_button("Cherry-pick").clicked();
            revert = ui.small_button("Revert").clicked();
        });
        if !body.trim().is_empty() {
            ui.add_space(Space::XS);
            egui::CollapsingHeader::new(egui::RichText::new("Description").small().color(p.text_dim))
                .id_salt(("commit-body", &hash))
                .show(ui, |ui| {
                    ui.add(egui::Label::new(egui::RichText::new(body.trim()).color(p.text)).wrap().selectable(true));
                });
        }
        ui.add_space(Space::SM);
        let sep = ui.min_rect().bottom();
        ui.painter().hline(ui.max_rect().x_range(), sep, Stroke::new(1.0, p.border));
        ui.add_space(Space::SM);

        // Files.
        let files = match files_state {
            None => {
                ui.spinner();
                return;
            }
            Some(Err(e)) => {
                ui.label(egui::RichText::new(e).color(p.deleted));
                return;
            }
            Some(Ok(files)) => files,
        };
        let tree_mode = self.settings.details_tree;
        let mut next_tree = None;
        let mut filter = self.view.details_filter.clone();
        ui.horizontal(|ui| {
            ui.label(
                egui::RichText::new(format!("{} file(s)", files.len()))
                    .font(semibold(TextSize::SM))
                    .color(p.text_dim),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let (icon, tip) = if tree_mode {
                    (Icon::List, "View as flat list")
                } else {
                    (Icon::Tree, "View as folder tree")
                };
                if widgets::icon_button(ui, icon, tip).clicked() {
                    next_tree = Some(!tree_mode);
                }
                if !filter.is_empty() && widgets::icon_button(ui, Icon::Close, "Clear filter").clicked() {
                    filter.clear();
                }
                let filter_resp = ui.add(
                    egui::TextEdit::singleline(&mut filter)
                        .hint_text("Filter…")
                        .desired_width(ui.available_width().max(60.0)),
                );
                widgets::active_filter_border(ui, &filter_resp, !filter.trim().is_empty());
            });
        });
        ui.add_space(Space::XS);

        let needle = filter.trim().to_lowercase();
        let filtered: Vec<(usize, &FileChange)> = files
            .iter()
            .enumerate()
            .filter(|(_, f)| {
                needle.is_empty()
                    || f.path.to_lowercase().contains(&needle)
                    || f.old_path.as_ref().is_some_and(|o| o.to_lowercase().contains(&needle))
            })
            .collect();
        let mut rows: Vec<DetailRow<'_>> = Vec::new();
        if tree_mode {
            let members: Vec<usize> = (0..filtered.len()).collect();
            build_detail_tree(&mut rows, &self.view.details_folded, &filtered, &members, 0, 0);
        } else {
            rows.extend(filtered.iter().map(|(i, f)| DetailRow::File(*i, *f, 0)));
        }

        let open = self.view.commits_diff.as_ref().map(|d| d.path.clone());
        let mut pick: Option<(usize, bool)> = None;
        let mut toggle_folder: Option<String> = None;
        let mut history = None;
        let mut copy = None;
        let file_row_h = crate::theme::metrics(ui).file_row_h;
        ui.spacing_mut().item_spacing.y = 0.0;
        egui::ScrollArea::vertical()
            .id_salt(("commit-files", &hash))
            .auto_shrink([false, false])
            .show_rows(ui, file_row_h, rows.len(), |ui, range| {
                for r in range {
                    let (rect, response) = ui
                        .allocate_exact_size(vec2(ui.available_width(), file_row_h), Sense::click());
                    let response = response.pointer();
                    match &rows[r] {
                        DetailRow::Folder { dir, label, depth, open: folded_open } => {
                            if response.hovered() {
                                ui.painter().rect_filled(rect, Radius::MD, p.hover);
                            }
                            let x = rect.left() + 4.0 + *depth as f32 * 14.0;
                            let y = rect.center().y;
                            let chev = if *folded_open { Icon::ChevronDown } else { Icon::ChevronRight };
                            widgets::paint_icon(
                                ui.painter(),
                                egui::Rect::from_center_size(pos2(x + 6.0, y), vec2(12.0, 12.0)),
                                chev,
                                p.text_dim,
                            );
                            widgets::paint_icon(
                                ui.painter(),
                                egui::Rect::from_center_size(pos2(x + 21.0, y), vec2(15.0, 15.0)),
                                Icon::Folder,
                                p.text_dim,
                            );
                            widgets::text_line(
                                ui.painter(),
                                pos2(x + 32.0, y),
                                (rect.right() - x - 40.0).max(20.0),
                                &[(label.as_str(), FontId::proportional(TextSize::MD), p.text)],
                            );
                            if response.clicked() {
                                toggle_folder = Some(dir.clone());
                            }
                            response.context_menu(|ui| {
                                if ui.button("Copy path").clicked() {
                                    copy = Some(dir.clone());
                                    ui.close();
                                }
                            });
                        }
                        DetailRow::File(idx, file, depth) => {
                            let idx = *idx;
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
                            let response = response.on_hover_text(match &file.old_path {
                                Some(old) => format!("{old} → {}\nDouble-click to open in new tab", file.path),
                                None => format!("{}\nDouble-click to open in new tab", file.path),
                            });
                            if response.middle_clicked() || response.double_clicked() {
                                pick = Some((idx, true));
                            } else if response.clicked() {
                                pick = Some((idx, false));
                            }
                            response.context_menu(|ui| {
                                if ui.button("Open diff in new tab").clicked() {
                                    pick = Some((idx, true));
                                    ui.close();
                                }
                                if ui.button("File history").clicked() {
                                    history = Some(file.path.clone());
                                    ui.close();
                                }
                                if ui.button("Copy path").clicked() {
                                    copy = Some(file.path.clone());
                                    ui.close();
                                }
                            });
                        }
                    }
                }
            });
        if rows.is_empty() && !files.is_empty() {
            ui.label(egui::RichText::new("No files match the filter.").color(p.text_dim));
        }

        self.view.details_filter = filter;
        if let Some(tree) = next_tree {
            self.settings.set_details_tree(tree);
        }
        if let Some(dir) = toggle_folder
            && !self.view.details_folded.remove(&dir)
        {
            self.view.details_folded.insert(dir);
        }
        if let Some(text) = copy {
            ui.ctx().copy_text(text);
        }
        if copy_hash {
            ui.ctx().copy_text(hash.clone());
            self.toasts.push(ToastKind::Success, "Commit hash copied", "");
        }
        if let Some(repo) = self.selected().cloned() {
            use crate::ui::dialogs::Dialog;
            if new_branch {
                self.dialog = Some(Dialog::NewBranch {
                    repo: repo.clone(),
                    start: hash.clone(),
                    name: String::new(),
                    switch: true,
                });
            }
            if new_tag {
                self.dialog = Some(Dialog::NewTag {
                    repo: repo.clone(),
                    hash: hash.clone(),
                    name: String::new(),
                    message: String::new(),
                });
            }
            if cherry_pick {
                self.dialog = Some(Dialog::confirm(repo.clone(), crate::ui::jobs::Op::CherryPick(hash.clone())));
            }
            if revert {
                self.dialog = Some(Dialog::confirm(repo, crate::ui::jobs::Op::Revert(hash.clone())));
            }
        }
        if let Some(path) = history {
            self.open_history(path);
        }
        match pick {
            Some((i, true)) => self.open_readonly_in_list_in_tab(files, i, hash, true),
            Some((i, false)) => self.show_commit_file(&hash, files[i].clone()),
            None => {}
        }
    }
}
