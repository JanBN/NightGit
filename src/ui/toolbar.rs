//! Main toolbar (open-in tools, history filters, find) and the "operation in progress" banner.
use crate::ui::widgets::Pointer as _;
use crate::theme::{Space, TextSize};
use crate::app::{App, repo_name};
use crate::launcher::Tool;
use crate::model::ChangeKind;
use crate::settings_db::ShortcutAction;
use crate::theme::Palette;
use crate::ui::dialogs::Dialog;
use crate::ui::fonts::semibold;
use crate::ui::jobs::{Op, Then};
use crate::ui::nav::Page;
use crate::ui::widgets::{self, Icon};
use egui::{FontId, Frame, Key, Margin, Modifiers, Panel, RichText, vec2};

/// Split tools into buttons that fit `width` (most used first) and an overflow menu.
fn split_tools(tools: &[Tool], width: f32) -> (Vec<Tool>, Vec<Tool>) {
    let button = |t: &Tool| t.label().len() as f32 * 6.4 + 24.0;
    let rank = |t: &Tool| match t {
        Tool::VsCode => 0,
        Tool::ClaudeCode => 1,
        Tool::Cursor => 2,
        Tool::Antigravity => 3,
        Tool::Terminal => 4,
        Tool::Explorer => 5,
        Tool::VsCodeInsiders => 6,
        Tool::AntigravityIde => 7,
    };
    let mut ranked = tools.to_vec();
    ranked.sort_by_key(rank);
    let everything: f32 = tools.iter().map(button).sum();
    // Reserve room for the "More" button only if something has to go into it.
    let mut left = if everything <= width { everything } else { width - 60.0 };
    let fitting = ranked
        .iter()
        .take_while(|t| {
            left -= button(t);
            left >= -0.5
        })
        .count();
    let in_bar = |t: &Tool| ranked[..fitting].contains(t);
    tools.iter().copied().partition(in_bar)
}

impl App {
    pub(crate) fn toolbar_ui(&mut self, ui: &mut egui::Ui) {
        let Some(repo) = self.selected().cloned() else {
            return;
        };
        let p = Palette::of(ui);

        // Row 1: repository and external tools.
        let row_h = crate::theme::metrics(ui).toolbar_height;
        ui.allocate_ui_with_layout(
            vec2(ui.available_width(), row_h),
            egui::Layout::right_to_left(egui::Align::Center),
            |ui| {
                widgets::ghost(ui);
                let cmd_sc = self.settings.binding(ShortcutAction::CommandPalette).format();
                if ui
                    .button(RichText::new("Commands").font(FontId::proportional(TextSize::SM)).color(p.text_dim))
                    .on_hover_text(format!("Command Palette ({cmd_sc})"))
                    .clicked()
                {
                    self.open_command_palette();
                }
                ui.add_space(Space::XS);
                if ui
                    .button(RichText::new("Reflog").font(FontId::proportional(TextSize::SM)).color(p.text_dim))
                    .on_hover_text("Where HEAD has been; recover lost commits")
                    .clicked()
                {
                    self.open_reflog();
                }
                let uninit = self
                    .view
                    .submodule_list
                    .items()
                    .map_or(0, |list| {
                        list.iter()
                            .filter(|s| s.state == crate::git::SubmoduleState::Uninitialized)
                            .count()
                    });
                if uninit > 0
                    && ui
                        .button(
                            RichText::new(format!("Init submodules ({uninit})"))
                                .font(FontId::proportional(TextSize::SM))
                                .color(p.modified),
                        )
                        .on_hover_text("git submodule update --init --recursive")
                        .clicked()
                {
                    self.run_op(
                        repo.clone(),
                        crate::ui::jobs::Op::SubmoduleUpdate {
                            path: None,
                            init: true,
                            recursive: true,
                            remote: false,
                            force: false,
                        },
                    );
                }
                ui.add_space(Space::XS);

                if let Some((_, az)) = self.view.azure_repo.clone() {
                    let mut az_url: Option<String> = None;
                    let mut az_create_pr = false;
                    let mut az_refresh = false;
                    let menu = widgets::dropdown_button(
                        ui,
                        RichText::new("Azure").font(FontId::proportional(TextSize::SM)).color(p.accent),
                    );
                    egui::Popup::menu(&menu).show(|ui| {
                            ui.set_min_width(210.0);
                            if widgets::external_button(ui, "Open Repository on Azure DevOps").clicked() {
                                az_url = Some(az.repo_url());
                                ui.close();
                            }
                            if widgets::external_button(ui, "Open Pull Requests").clicked() {
                                az_url = Some(az.pull_requests_url());
                                ui.close();
                            }
                            if ui.button("Create Pull Request…").clicked() {
                                az_create_pr = true;
                                ui.close();
                            }
                            ui.separator();
                            if widgets::external_button(ui, "Open Pipelines").clicked() {
                                az_url = Some(az.pipelines_url());
                                ui.close();
                            }
                            if widgets::external_button(ui, "Open Boards / Work Items").clicked() {
                                az_url = Some(az.boards_url());
                                ui.close();
                            }
                            ui.separator();
                            if ui.button("Refresh Azure Status").clicked() {
                                az_refresh = true;
                                ui.close();
                            }
                    });
                    if let Some(url) = az_url {
                        self.open_azure_url(&url);
                    }
                    if az_create_pr {
                        self.open_create_pr_dialog(&repo, &az);
                    }
                    if az_refresh {
                        self.refresh_azure();
                    }
                    ui.add_space(Space::XS);
                }

                if let Some((_, gh)) = self.view.github_repo.clone() {
                    let mut gh_url: Option<String> = None;
                    let mut gh_create_pr = false;
                    let mut gh_refresh = false;
                    let menu = widgets::dropdown_button(
                        ui,
                        RichText::new("GitHub").font(FontId::proportional(TextSize::SM)).color(p.accent),
                    );
                    egui::Popup::menu(&menu).show(|ui| {
                            ui.set_min_width(210.0);
                            if widgets::external_button(ui, "Open Repository on GitHub").clicked() {
                                gh_url = Some(gh.repo_url());
                                ui.close();
                            }
                            if widgets::external_button(ui, "Open Pull Requests").clicked() {
                                gh_url = Some(gh.pull_requests_url());
                                ui.close();
                            }
                            if ui.button("Create Pull Request…").clicked() {
                                gh_create_pr = true;
                                ui.close();
                            }
                            ui.separator();
                            if widgets::external_button(ui, "Open Actions").clicked() {
                                gh_url = Some(gh.actions_url());
                                ui.close();
                            }
                            if widgets::external_button(ui, "Open Issues").clicked() {
                                gh_url = Some(gh.issues_url());
                                ui.close();
                            }
                            if widgets::external_button(ui, "Open Releases").clicked() {
                                gh_url = Some(gh.releases_url());
                                ui.close();
                            }
                            ui.separator();
                            if ui.button("Refresh GitHub Status").clicked() {
                                gh_refresh = true;
                                ui.close();
                            }
                    });
                    if let Some(url) = gh_url {
                        self.open_github_url(&url);
                    }
                    if gh_create_pr {
                        self.open_create_github_pr_dialog(&repo, &gh);
                    }
                    if gh_refresh {
                        self.refresh_github();
                    }
                    ui.add_space(Space::XS);
                }

                let mut open = None;
                let (shown, more) = split_tools(&self.tools, (ui.available_width() - 260.0).min(240.0));
                if !more.is_empty() {
                    ui.menu_button(if shown.is_empty() { "Open in" } else { "More" }, |ui| {
                        for &tool in &more {
                            if ui.button(tool.label()).clicked() {
                                open = Some(tool);
                                ui.close();
                            }
                        }
                    });
                }
                for &tool in shown.iter().rev() {
                    if ui
                        .button(tool.label())
                        .on_hover_text(format!("Open in {}", tool.label()))
                        .clicked()
                    {
                        open = Some(tool);
                    }
                }
                if let Some(tool) = open {
                    self.jobs.open_tool(tool, repo.clone());
                }

                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    let can_back = !self.view.nav_back.is_empty() || self.has_active_view();
                    let can_fwd = !self.view.nav_forward.is_empty();
                    let back = ui.add_enabled_ui(can_back, |ui| {
                        widgets::icon_button(ui, Icon::ArrowLeft, "Back (Alt+←)")
                    });
                    if back.inner.clicked() {
                        self.nav_back();
                    }
                    let forward = ui.add_enabled_ui(can_fwd, |ui| {
                        widgets::icon_button(ui, Icon::ArrowRight, "Forward (Alt+→)")
                    });
                    if forward.inner.clicked() {
                        self.nav_forward();
                    }
                    ui.add_space(Space::XS);
                    let name = repo_name(&repo);
                    let path = repo.display().to_string();
                    widgets::elided_label(
                        ui,
                        &[
                            (&name, semibold(TextSize::LG), p.text),
                            ("   ", FontId::proportional(TextSize::SM), p.text_dim),
                            (&path, FontId::proportional(TextSize::SM), p.text_dim),
                        ],
                    )
                    .on_hover_text(path.clone());
                });
            },
        );
        ui.add_space(2.0);

        // Row 2: navigation.
        self.tabs_ui(ui);
        if self.page != Page::Graph || self.has_active_view() {
            return;
        }
        ui.add_space(Space::XS);

        // Row 3: history filters and find.
        let mut reload = false;
        ui.allocate_ui_with_layout(
            vec2(ui.available_width(), 28.0),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                let combo_width = (ui.available_width() * 0.2).clamp(90.0, 180.0);
                let include_remotes = self.view.log_options.include_remotes;
                let mut branches: Vec<(String, bool, bool)> = self
                    .view
                    .branches
                    .iter()
                    .filter(|b| !b.is_remote || include_remotes)
                    .map(|b| {
                        (
                            b.name.clone(),
                            b.is_current,
                            self.settings.is_favorite_branch(&repo, &b.name),
                        )
                    })
                    .collect();
                branches.sort_by_key(|(_, _, fav)| !*fav);
                let options = &mut self.view.log_options;
                let mut branch_items = Vec::with_capacity(branches.len() + 1);
                branch_items.push(widgets::PickerItem {
                    value: None,
                    label: "All branches".into(),
                });
                for (name, is_current, fav) in &branches {
                    let mut label = if *is_current {
                        format!("{name}  (current)")
                    } else {
                        name.clone()
                    };
                    if *fav {
                        label = format!("★ {label}");
                    }
                    branch_items.push(widgets::PickerItem {
                        value: Some(name.as_str()),
                        label: label.into(),
                    });
                }
                let branch_changed = ui
                    .add_enabled_ui(!options.current_branch, |ui| {
                        widgets::searchable_picker(
                            ui,
                            "branch-filter",
                            combo_width,
                            &mut options.branch,
                            "All branches",
                            "Type to filter branches…",
                            &branch_items,
                        )
                    })
                    .inner;
                reload |= branch_changed;

                let authors = &self.view.authors;
                egui::ComboBox::from_id_salt("author-filter")
                    .width(combo_width)
                    .height(420.0)
                    .truncate()
                    .selected_text(options.author.as_deref().unwrap_or("All authors"))
                    .show_ui(ui, |ui| {
                        reload |= ui
                            .selectable_value(&mut options.author, None, "All authors")
                            .changed();
                        for author in authors {
                            let value = Some(author.clone());
                            reload |= ui
                                .selectable_value(&mut options.author, value, author)
                                .changed();
                        }
                    })
                    .response
                    .pointer();

                reload |= ui
                    .checkbox(&mut options.include_remotes, "Remote").pointer()
                    .on_hover_text("Show remote branches")
                    .changed();

                if ui
                    .checkbox(&mut options.current_branch, "Current branch")
                    .pointer()
                    .on_hover_text("Show only commits on the current branch (HEAD)")
                    .changed()
                {
                    if options.current_branch {
                        options.branch = None;
                    }
                    self.settings.set_history_current_branch(options.current_branch);
                    reload = true;
                }

                if widgets::icon_button(ui, Icon::Refresh, "Refresh (F5)").clicked() {
                    self.request_status(&repo);
                    self.reload_history();
                }
                if !self.view.commits.is_empty()
                    && ui
                        .add(egui::Button::new("HEAD").small().frame_when_inactive(false))
                        .on_hover_text("Jump to HEAD commit in graph")
                        .clicked()
                    && let Some(hash) = self.view.graph.jump_to_head()
                {
                    let ctx = ui.ctx().clone();
                    self.graph_action(&ctx, crate::graph::GraphAction::SelectCommit(hash));
                }
                if self.view.log_loading {
                    const SPINNER_DELAY: std::time::Duration = std::time::Duration::from_millis(1500);
                    let elapsed = self.view.log_loading_since.map_or(SPINNER_DELAY, |t| t.elapsed());
                    if elapsed >= SPINNER_DELAY {
                        ui.add(egui::Spinner::new().size(14.0));
                    } else {
                        ui.ctx().request_repaint_after(SPINNER_DELAY - elapsed);
                    }
                }

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    self.find_ui(ui);
                });
            },
        );
        if reload {
            self.request_log();
        }
    }

    /// Find box with "X of Y"; Enter goes to the next match, Shift+Enter to the previous.
    fn find_ui(&mut self, ui: &mut egui::Ui) {
        let p = Palette::of(ui);
        let id = egui::Id::unique("find-commit");
        if ui.input_mut(|i| i.consume_key(Modifiers::COMMAND | Modifiers::ALT, Key::F)) {
            ui.memory_mut(|m| m.request_focus(id));
        }
        let searching = !self.view.search.is_empty();
        let mut step = None;
        if searching {
            // Right-to-left layout: "next" is added first so it ends up rightmost.
            if widgets::icon_button(ui, Icon::ChevronDown, "Next (Enter)").clicked() {
                step = Some(true);
            }
            if widgets::icon_button(ui, Icon::ChevronUp, "Previous (Shift+Enter)").clicked() {
                step = Some(false);
            }
            let (current, total) = self.view.graph.search_info();
            let text = if total == 0 {
                "No results".to_owned()
            } else {
                format!("{current} of {total}")
            };
            ui.label(RichText::new(text).small().color(p.text_dim));
        }

        let width = ui.available_width().min(230.0);
        if width < 60.0 {
            return;
        }
        let edit = ui.add(
            egui::TextEdit::singleline(&mut self.view.search)
                .id(id)
                .hint_text("Find commits  (Ctrl+Alt+F)")
                .desired_width(width - 18.0)
                .margin(Margin::symmetric(8, 4)),
        );
        crate::ui::widgets::active_filter_border(ui, &edit, !self.view.search.trim().is_empty());
        if edit.changed() {
            self.view.graph.set_search(&self.view.search);
        }
        if edit.lost_focus() {
            let (enter, shift) = ui.input(|i| (i.key_pressed(Key::Enter), i.modifiers.shift));
            if enter {
                step = Some(!shift);
                edit.request_focus();
            }
        }
        if let Some(forward) = step {
            self.view.overlay = None;
            self.view.active_diff_tab = None;
            self.view.graph.search_step(forward);
        }
    }

    /// Merge / rebase / ... in progress, or conflicts left behind by a stash or squash.
    pub(crate) fn banner_ui(&mut self, ui: &mut egui::Ui) {
        let Some(repo) = self.selected().cloned() else {
            return;
        };
        let Some(state) = self.repos.get(&repo) else {
            return;
        };
        let operation = state.operation;
        let conflicts = state.status.as_ref().map_or(0, |s| {
            s.unstaged
                .iter()
                .filter(|c| c.kind == ChangeKind::Conflicted)
                .count()
        });
        if operation.is_none() && conflicts == 0 {
            return;
        }
        let p = Palette::of(ui);
        let idle = state.allows(&Op::Abort);
        let has_message = !state.draft.trim().is_empty();
        let title = match operation {
            Some(operation) => {
                let mut title = operation.to_owned();
                title[..1].make_ascii_uppercase();
                format!("{title} in progress")
            }
            None => "Unresolved conflicts".to_owned(),
        };
        let next = if conflicts > 0 {
            format!("{conflicts} conflicted file(s) to resolve.")
        } else {
            "All conflicts resolved. Continue to finish.".to_owned()
        };
        let (mut resolve, mut resume, mut skip, mut abort) = (false, false, false, false);
        Panel::top("operation-banner")
            .frame(
                Frame::new()
                    .fill(p.bg.lerp_to_gamma(p.conflict, 0.14))
                    .inner_margin(Margin::symmetric(12, 6)),
            )
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let label = match operation {
                            Some(operation) => format!("Abort {operation}"),
                            None => "Reset…".to_owned(),
                        };
                        abort = ui.add_enabled(idle, egui::Button::new(label)).clicked();
                        if operation.is_some_and(|o| o != "merge") {
                            skip = ui.add_enabled(idle, egui::Button::new("Skip")).clicked();
                        }
                        if operation.is_some() {
                            resume = ui
                                .add_enabled(
                                    idle && conflicts == 0,
                                    egui::Button::new("Continue"),
                                )
                                .clicked();
                        }
                        if conflicts > 0 {
                            resolve =
                                widgets::primary_button(ui, "Resolve conflicts", 0.0).clicked();
                        }
                        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                            ui.label(RichText::new(title).font(semibold(TextSize::MD)).color(p.conflict));
                            ui.add(egui::Label::new(next).truncate());
                        });
                    });
                });
            });
        if resolve {
            self.open_conflicts(None);
        }
        if resume {
            // A merge is finished by committing, so the message box is respected.
            if operation == Some("merge") && has_message {
                self.commit(repo.clone(), false, Then::Nothing);
            } else {
                self.run_op(repo.clone(), Op::Continue);
            }
        }
        if skip {
            self.dialog = Some(Dialog::confirm(repo.clone(), Op::Skip));
        }
        if abort {
            let op = if operation.is_some() { Op::Abort } else { Op::ResetConflicts };
            self.dialog = Some(Dialog::confirm(repo, op));
        }
    }
}
