//! Source control sidebar: branch header, sync buttons and the commit box.
use crate::app::App;
use crate::git;
use crate::theme::Palette;
use crate::ui::dialogs::Dialog;
use crate::ui::fonts::semibold;
use crate::ui::jobs::{Op, Then};
use crate::ui::nav::Page;
use crate::ui::widgets::{self, Icon};
use egui::{FontId, Key, Modifiers, RichText, Sense, vec2};

enum Action {
    Op(Op),
    Confirm(Op),
    StashDialog,
    Go(Page),
    Switcher,
    Reflog,
}

impl App {
    pub(crate) fn scm_ui(&mut self, ui: &mut egui::Ui) {
        let Some(repo) = self.selected().cloned() else {
            return;
        };
        let p = Palette::of(ui);

        let flat = self.config.flat_changes;
        let mut toggle_view = false;
        let mut toggle_filter = false;
        let mut collapse = false;
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("SOURCE CONTROL")
                    .font(semibold(11.5))
                    .color(p.text_dim),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                collapse = widgets::icon_button(
                    ui,
                    Icon::Close,
                    "Hide Source Control sidebar (Ctrl+2)",
                )
                .clicked();
                let (icon, tip) = if flat {
                    (Icon::Tree, "View changes as a tree")
                } else {
                    (Icon::List, "View changes as a list")
                };
                toggle_view = widgets::icon_button(ui, icon, tip).clicked();
                let filter_tip = if self.view.changes.filter_open {
                    "Hide changed files filter"
                } else {
                    "Filter changed files"
                };
                let search_resp = widgets::icon_button(ui, Icon::Search, filter_tip);
                if !self.view.changes.filter.is_empty() {
                    let yellow = if ui.visuals().dark_mode {
                        egui::Color32::from_rgb(0xf5, 0xc4, 0x00)
                    } else {
                        egui::Color32::from_rgb(0xd9, 0x8a, 0x00)
                    };
                    ui.painter().rect_stroke(
                        search_resp.rect,
                        5.0,
                        egui::Stroke::new(1.5, yellow),
                        egui::StrokeKind::Inside,
                    );
                }
                toggle_filter = search_resp.clicked();
            });
        });
        if collapse {
            self.toggle_scm_sidebar();
            return;
        }
        if toggle_view {
            self.config.flat_changes = !flat;
            self.save_config();
        }
        if toggle_filter {
            self.view.changes.filter_open = !self.view.changes.filter_open;
            if self.view.changes.filter_open {
                self.view.changes.focus_filter = true;
            }
        }
        let Some(state) = self.repos.get(&repo) else {
            return;
        };
        let Some(status) = &state.status else {
            match &state.error {
                Some(e) => widgets::empty_state(ui, "Repository unavailable", e),
                None => {
                    ui.vertical_centered(|ui| {
                        ui.add_space(40.0);
                        ui.spinner();
                    });
                }
            }
            return;
        };

        // Branch header: click the name to switch, "..." for the rarer sync actions.
        ui.add_space(2.0);
        let mut action = None;
        let published = status.upstream.is_some() && !status.detached;
        let can_write = state.task.is_none();
        let can_sync = can_write && state.net.is_none();
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let more = widgets::icon_button(ui, Icon::More, "More actions");
                egui::Popup::menu(&more).show(|ui| {
                    ui.set_min_width(210.0);
                    let mut item = |ui: &mut egui::Ui, label: &str, on: bool, what: Action| {
                        if ui.add_enabled(on, egui::Button::new(label)).clicked() {
                            action = Some(what);
                            ui.close();
                        }
                    };
                    let pull = can_sync && published;
                    item(ui, "Pull (rebase)", pull, Action::Op(Op::PullRebase));
                    item(ui, "Force push (with lease)…", pull, Action::Confirm(Op::ForcePush));
                    ui.separator();
                    let has_commit = can_write && !status.head.is_empty();
                    item(ui, "Undo last commit…", has_commit, Action::Confirm(Op::UndoCommit));
                    item(ui, "Stash with options…", can_write, Action::StashDialog);
                    ui.separator();
                    item(ui, "Switch branch…  (Ctrl+Shift+B)", true, Action::Switcher);
                    item(ui, "Manage branches", true, Action::Go(Page::Branches));
                    item(ui, "Remotes and tags", true, Action::Go(Page::Remotes));
                    item(ui, "Reflog", true, Action::Reflog);
                });
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    let name = if status.detached {
                        format!("detached at {}", status.branch)
                    } else {
                        status.branch.clone()
                    };
                    let upstream = match &status.upstream {
                        Some(u) => u.as_str(),
                        None if status.detached => "",
                        None => "not published",
                    };
                    let label = widgets::elided_label(
                        ui,
                        &[
                            (&name, semibold(15.0), p.text),
                            ("  ▾   ", FontId::proportional(11.5), p.text_dim),
                            (upstream, FontId::proportional(11.5), p.text_dim),
                        ],
                    );
                    let label = label.interact(Sense::click());
                    if label
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .on_hover_text(format!("Switch branch (Ctrl+Shift+B)\n{name}\n{upstream}"))
                        .clicked()
                    {
                        action = Some(Action::Switcher);
                    }
                });
            });
        });
        ui.add_space(2.0);

        // Fetch / Pull / Push / Stash.
        let running = |op: fn(&Op) -> bool| {
            state.net.as_ref().is_some_and(op) || state.task.as_ref().is_some_and(op)
        };
        let publish = status.upstream.is_none() && !status.detached;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            let width = (ui.available_width() - 12.0) / 4.0;

            let enabled = state.allows(&Op::Fetch);
            ui.add_enabled_ui(enabled || running(|o| matches!(o, Op::Fetch)), |ui| {
                let busy = running(|o| matches!(o, Op::Fetch));
                let r = widgets::tool_button(ui, width, Icon::Fetch, "Fetch", 0, busy);
                if r.on_hover_text("Fetch from remote").clicked() && enabled {
                    action = Some(Action::Op(Op::Fetch));
                }
            });

            let busy = running(|o| matches!(o, Op::Pull));
            let enabled = state.allows(&Op::Pull) && status.upstream.is_some();
            ui.add_enabled_ui(enabled || busy, |ui| {
                let r = widgets::tool_button(ui, width, Icon::Pull, "Pull", status.behind, busy);
                if r.on_hover_text(format!("Pull {} commit(s)", status.behind)).clicked() && enabled
                {
                    action = Some(Action::Op(Op::Pull));
                }
            });

            let busy = running(|o| matches!(o, Op::Push));
            let enabled = state.allows(&Op::Push) && !status.detached && !status.head.is_empty();
            ui.add_enabled_ui(enabled || busy, |ui| {
                let (icon, label, tip) = if publish {
                    (Icon::Publish, "Publish", "Publish branch (push and set upstream)".to_owned())
                } else {
                    (Icon::Push, "Push", format!("Push {} commit(s)", status.ahead))
                };
                let r = widgets::tool_button(ui, width, icon, label, status.ahead, busy);
                if r.on_hover_text(tip).clicked() && enabled {
                    action = Some(Action::Op(Op::Push));
                }
            });

            let busy = running(|o| matches!(o, Op::StashPush | Op::StashPop));
            let enabled = state.allows(&Op::StashPush);
            ui.add_enabled_ui(enabled || busy, |ui| {
                let r = widgets::tool_button(ui, width, Icon::Stash, "Stash", 0, busy);
                if enabled {
                    egui::Popup::menu(&r).show(|ui| {
                        if ui.button("Stash changes").clicked() {
                            action = Some(Action::Op(Op::StashPush));
                        }
                        if ui.button("Stash with options…").clicked() {
                            action = Some(Action::StashDialog);
                        }
                        if ui.button("Pop latest stash").clicked() {
                            action = Some(Action::Op(Op::StashPop));
                        }
                        if ui.button("View stashes").clicked() {
                            action = Some(Action::Go(Page::Stashes));
                        }
                    });
                }
            });
        });
        ui.add_space(4.0);

        // Commit box.
        let message_id = egui::Id::unique("commit-message");
        let committing = matches!(state.task, Some(Op::Commit { .. }));
        let can_commit = state.allows(&Op::StageAll)
            && (!status.staged.is_empty() || !status.unstaged.is_empty() || state.amend);
        let can_push = state.net.is_none() && !status.detached;
        let hint = format!("Message (Ctrl+Enter to commit on {})", status.branch);
        let mut amend = state.amend;
        let mut commit = (ui.memory(|m| m.has_focus(message_id))
            && ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Enter)))
        .then_some(Then::Nothing);
        let recall_last = !committing
            && state.draft.trim().is_empty()
            && !status.head.is_empty()
            && ui.memory(|m| m.has_focus(message_id))
            && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::ArrowUp));

        let staged_count = status.staged.len();
        let unstaged_count = status.unstaged.len();
        let subject_len = state.draft.lines().next().map_or(0, |l| l.chars().count());

        // Lazy-load signing config, commit template, and recent messages once per repo view.
        if self.view.signing_config.is_none() {
            self.view.signing_config = Some(git::commit_signing_info(&repo));
        }
        if self.view.commit_template.is_none() {
            self.view.commit_template = Some(git::commit_template(&repo));
        }

        const CONV_TYPES: [(&str, &str); 10] = [
            ("feat", "New feature"),
            ("fix", "Bug fix"),
            ("refactor", "Code refactoring"),
            ("docs", "Documentation"),
            ("test", "Tests"),
            ("perf", "Performance"),
            ("style", "Formatting / style"),
            ("build", "Build system / deps"),
            ("ci", "CI/CD"),
            ("chore", "Maintenance"),
        ];

        let mut apply_prefix: Option<&'static str> = None;
        let mut insert_template = false;
        let mut set_draft: Option<String> = None;
        let mut toggle_signing: Option<bool> = None;
        let mut insert_wi: Option<u64> = None;
        let mut load_wi = false;
        let mut load_gh_issues = false;

        // Compact commit helper toolbar: Conventional type, Template, History, Signing.
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            let type_btn = ui.small_button("Type ▾").on_hover_text("Insert Conventional Commit prefix");
            egui::Popup::menu(&type_btn).show(|ui| {
                ui.set_min_width(210.0);
                for (ty, desc) in CONV_TYPES {
                    if ui.button(format!("{ty}:  —  {desc}")).clicked() {
                        apply_prefix = Some(ty);
                        ui.close();
                    }
                }
            });

            if let Some(Some(_)) = &self.view.commit_template
                && ui.small_button("Template").on_hover_text("Insert repo commit.template / .gitmessage").clicked()
            {
                insert_template = true;
            }

            let hist_btn = ui.small_button("History ▾").on_hover_text("Recall a recent commit message");
            egui::Popup::menu(&hist_btn).show(|ui| {
                ui.set_min_width(260.0);
                let msgs = self
                    .view
                    .recent_messages
                    .get_or_insert_with(|| git::recent_commit_messages(&repo, 10));
                if msgs.is_empty() {
                    ui.label(RichText::new("No recent commits").color(p.text_dim));
                } else {
                    for msg in msgs.iter() {
                        let first_line = msg.lines().next().unwrap_or("").trim();
                        let preview: String = first_line.chars().take(46).collect();
                        let label = if first_line.chars().count() > 46 {
                            format!("{preview}…")
                        } else {
                            preview
                        };
                        if ui.button(label).on_hover_text(msg).clicked() {
                            set_draft = Some(msg.clone());
                            ui.close();
                        }
                    }
                }
            });

            if self.view.azure_repo.is_some() {
                let wi_btn = ui
                    .small_button("# Work Item ▾")
                    .on_hover_text("Link an Azure DevOps Work Item (#ID)");
                egui::Popup::menu(&wi_btn).show(|ui| {
                    ui.set_min_width(270.0);
                    if self.view.azure_work_items.data.is_none() && !self.view.azure_work_items.loading {
                        load_wi = true;
                    }
                    if self.view.azure_work_items.loading {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label("Loading assigned work items…");
                        });
                    } else if let Some(Ok(items)) = &self.view.azure_work_items.data {
                        if items.is_empty() {
                            ui.label(RichText::new("No active work items assigned to you").color(p.text_dim));
                        } else {
                            egui::ScrollArea::vertical().max_height(200.0).show(ui, |ui| {
                                for wi in items {
                                    let label = format!("#{} [{}] {}", wi.id, wi.work_item_type, wi.title);
                                    if ui.button(label).clicked() {
                                        insert_wi = Some(wi.id);
                                        ui.close();
                                    }
                                }
                            });
                        }
                    } else if let Some(Err(e)) = &self.view.azure_work_items.data {
                        ui.label(RichText::new(e).small().color(p.deleted));
                    }
                    ui.separator();
                    if ui.button("Refresh work items").clicked() {
                        load_wi = true;
                    }
                });
            }

            if self.view.github_repo.is_some() {
                let gh_btn = ui
                    .small_button("# Issue ▾")
                    .on_hover_text("Link a GitHub Issue (#number)");
                egui::Popup::menu(&gh_btn).show(|ui| {
                    ui.set_min_width(270.0);
                    if self.view.github_issues.data.is_none() && !self.view.github_issues.loading {
                        load_gh_issues = true;
                    }
                    if self.view.github_issues.loading {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label("Loading open issues…");
                        });
                    } else if let Some(Ok(items)) = &self.view.github_issues.data {
                        if items.is_empty() {
                            ui.label(RichText::new("No open issues found").color(p.text_dim));
                        } else {
                            egui::ScrollArea::vertical().max_height(200.0).show(ui, |ui| {
                                for issue in items {
                                    let label = format!("#{} {}", issue.number, issue.title);
                                    if ui.button(label).clicked() {
                                        insert_wi = Some(issue.number);
                                        ui.close();
                                    }
                                }
                            });
                        }
                    } else if let Some(Err(e)) = &self.view.github_issues.data {
                        ui.label(RichText::new(e).small().color(p.deleted));
                    }
                    ui.separator();
                    if ui.button("Refresh issues").clicked() {
                        load_gh_issues = true;
                    }
                });
            }

            if let Some(sig) = &self.view.signing_config {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let fmt = sig.format.to_ascii_uppercase();
                    let (label, col, tip) = if sig.gpgsign {
                        (
                            format!("Signed ({fmt})"),
                            p.added,
                            format!("Commit signing enabled ({})\nKey: {}\nClick to disable", sig.format, if sig.signing_key.is_empty() { "default" } else { &sig.signing_key }),
                        )
                    } else {
                        (
                            "Unsigned".to_string(),
                            p.text_dim,
                            format!("Commit signing disabled ({})\nClick to enable commit.gpgsign", sig.format),
                        )
                    };
                    if ui
                        .add(egui::Button::new(RichText::new(label).small().color(col)).frame_when_inactive(false))
                        .on_hover_text(tip)
                        .clicked()
                    {
                        toggle_signing = Some(!sig.gpgsign);
                    }
                });
            }

            if self.view.github_repo.is_some() {
                let gh_btn = ui
                    .small_button("# Issue ▾")
                    .on_hover_text("Link a GitHub Issue (#number)");
                egui::Popup::menu(&gh_btn).show(|ui| {
                    ui.set_min_width(270.0);
                    if self.view.github_issues.data.is_none() && !self.view.github_issues.loading {
                        load_gh_issues = true;
                    }
                    if self.view.github_issues.loading {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label("Loading open issues…");
                        });
                    } else if let Some(Ok(items)) = &self.view.github_issues.data {
                        if items.is_empty() {
                            ui.label(RichText::new("No open issues found").color(p.text_dim));
                        } else {
                            egui::ScrollArea::vertical().max_height(200.0).show(ui, |ui| {
                                for issue in items {
                                    let label = format!("#{} {}", issue.number, issue.title);
                                    if ui.button(label).clicked() {
                                        insert_wi = Some(issue.number);
                                        ui.close();
                                    }
                                }
                            });
                        }
                    } else if let Some(Err(e)) = &self.view.github_issues.data {
                        ui.label(RichText::new(e).small().color(p.deleted));
                    }
                    ui.separator();
                    if ui.button("Refresh issues").clicked() {
                        load_gh_issues = true;
                    }
                });
            }
        });

        // Live Conventional Commits prefix suggestions when typing the start of a subject.
        let first_line = state.draft.lines().next().unwrap_or("");
        let typing_prefix = !first_line.is_empty()
            && !first_line.contains(':')
            && !first_line.contains(' ')
            && first_line.len() <= 8;
        if typing_prefix && ui.memory(|m| m.has_focus(message_id)) {
            let low = first_line.to_ascii_lowercase();
            let matches: Vec<&str> = CONV_TYPES
                .iter()
                .map(|(t, _)| *t)
                .filter(|t| t.starts_with(&low) && *t != low)
                .take(4)
                .collect();
            if !matches.is_empty() {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    for ty in matches {
                        if ui.small_button(format!("{ty}:")).clicked() {
                            apply_prefix = Some(ty);
                        }
                    }
                });
            }

            if self.view.github_repo.is_some() {
                let gh_btn = ui
                    .small_button("# Issue ▾")
                    .on_hover_text("Link a GitHub Issue (#number)");
                egui::Popup::menu(&gh_btn).show(|ui| {
                    ui.set_min_width(270.0);
                    if self.view.github_issues.data.is_none() && !self.view.github_issues.loading {
                        load_gh_issues = true;
                    }
                    if self.view.github_issues.loading {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label("Loading open issues…");
                        });
                    } else if let Some(Ok(items)) = &self.view.github_issues.data {
                        if items.is_empty() {
                            ui.label(RichText::new("No open issues found").color(p.text_dim));
                        } else {
                            egui::ScrollArea::vertical().max_height(200.0).show(ui, |ui| {
                                for issue in items {
                                    let label = format!("#{} {}", issue.number, issue.title);
                                    if ui.button(label).clicked() {
                                        insert_wi = Some(issue.number);
                                        ui.close();
                                    }
                                }
                            });
                        }
                    } else if let Some(Err(e)) = &self.view.github_issues.data {
                        ui.label(RichText::new(e).small().color(p.deleted));
                    }
                    ui.separator();
                    if ui.button("Refresh issues").clicked() {
                        load_gh_issues = true;
                    }
                });
            }
        }

        if let Some(state) = self.repos.get_mut(&repo) {
            if let Some(ty) = apply_prefix {
                let prefix = format!("{ty}: ");
                if let Some((first, rest)) = state.draft.split_once('\n') {
                    let stripped = first
                        .split_once(": ")
                        .map(|(p, r)| if CONV_TYPES.iter().any(|(t, _)| p.starts_with(t)) { r } else { first })
                        .unwrap_or(if typing_prefix { "" } else { first });
                    state.draft = format!("{prefix}{stripped}\n{rest}");
                } else {
                    let first = state.draft.as_str();
                    let stripped = first
                        .split_once(": ")
                        .map(|(p, r)| if CONV_TYPES.iter().any(|(t, _)| p.starts_with(t)) { r } else { first })
                        .unwrap_or(if typing_prefix { "" } else { first });
                    state.draft = format!("{prefix}{stripped}");
                }
            }
            if insert_template && let Some(Some(tmpl)) = &self.view.commit_template {
                if state.draft.trim().is_empty() {
                    state.draft = tmpl.clone();
                } else {
                    state.draft.push_str("\n\n");
                    state.draft.push_str(tmpl);
                }
            }
            if let Some(id) = insert_wi {
                let tag = format!("#{id}");
                if !state.draft.contains(&tag) {
                    if state.draft.is_empty() || state.draft.ends_with([' ', '\n']) {
                        state.draft.push_str(&format!("{tag} "));
                    } else {
                        state.draft.push_str(&format!(" {tag}"));
                    }
                }
            }
            if let Some(msg) = set_draft {
                state.draft = msg;
            }
            egui::ScrollArea::vertical()
                .id_salt("commit-message-scroll")
                .max_height(150.0)
                .show(ui, |ui| {
                    ui.add_enabled(
                        !committing,
                        egui::TextEdit::multiline(&mut state.draft)
                            .id(message_id)
                            .hint_text(hint)
                            .desired_rows(3)
                            .desired_width(f32::INFINITY)
                            .margin(egui::Margin::symmetric(8, 6)),
                    );
                });
        }
        if subject_len > 0 {
            let color = if subject_len > 72 {
                p.deleted
            } else if subject_len > 50 {
                p.modified
            } else {
                p.text_dim
            };
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                ui.label(
                    RichText::new(format!("{subject_len} / 72"))
                        .font(FontId::proportional(10.5))
                        .color(color),
                )
                .on_hover_text("Recommended subject line length: ≤ 50 (hard wrap 72)");
            });
        }

        // Commit button with its variants.
        let was_amend = amend;
        let label = match (committing, amend) {
            (true, _) => "Committing…".to_owned(),
            (false, true) => "Amend commit".to_owned(),
            (false, false) if staged_count > 0 => format!("Commit ({staged_count} staged)"),
            (false, false) if unstaged_count > 0 => format!("Commit all ({unstaged_count})"),
            (false, false) => "Commit".to_owned(),
        };
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            let width = ui.available_width() - 32.0;
            ui.add_enabled_ui(can_commit && !committing, |ui| {
                if widgets::primary_button(ui, &label, width).clicked() {
                    commit = Some(Then::Nothing);
                }
            });
            let (rect, response) = ui.allocate_exact_size(vec2(30.0, 30.0), Sense::click());
            ui.painter().rect_filled(rect, 6.0, p.accent);
            widgets::paint_icon(ui.painter(), rect, Icon::ChevronDown, p.accent_text);
            response.widget_info(|| {
                egui::WidgetInfo::labeled(egui::Role::Button, true, "More commit options")
            });
            let response = response.on_hover_text("More commit options");
            egui::Popup::menu(&response).show(|ui| {
                ui.set_min_width(200.0);
                let ready = can_commit && !committing;
                for (label, then, on) in [
                    ("Commit", Then::Nothing, ready),
                    ("Commit & Push", Then::Push, ready && can_push),
                    ("Commit & Sync", Then::Sync, ready && can_push),
                ] {
                    if ui.add_enabled(on, egui::Button::new(label)).clicked() {
                        commit = Some(then);
                        ui.close();
                    }
                }
                ui.separator();
                if ui.checkbox(&mut amend, "Amend last commit").changed() {
                    ui.close();
                }
            });
        });
        if amend {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Amending the last commit").small().color(p.modified));
                if ui.small_button("Cancel").clicked() {
                    amend = false;
                }
            });
        }
        ui.add_space(6.0);

        if load_wi
            && let Some((_, az)) = self.view.azure_repo.clone()
        {
            self.load_azure_work_items(&az);
        }
        if load_gh_issues
            && let Some((_, gh)) = self.view.github_repo.clone()
        {
            self.load_github_issues(
                &gh,
                crate::ui::github_page::GhIssueFilter::Open,
                false,
            );
        }
        if amend != was_amend {
            self.set_amend(&repo, amend);
        }
        if let Some(enabled) = toggle_signing {
            match git::set_commit_gpgsign(&repo, enabled) {
                Ok(()) => {
                    self.view.signing_config = Some(git::commit_signing_info(&repo));
                }
                Err(e) => {
                    self.toasts.push(crate::ui::toasts::ToastKind::Error, "Signing config failed", e);
                }
            }
        }
        if recall_last {
            self.fill_head_message(&repo);
        }
        match action {
            Some(Action::Op(op)) => self.run_op(repo.clone(), op),
            Some(Action::Confirm(op)) => self.dialog = Some(Dialog::confirm(repo.clone(), op)),
            Some(Action::StashDialog) => self.new_stash(),
            Some(Action::Go(page)) => self.go(page),
            Some(Action::Switcher) => self.open_switcher(),
            Some(Action::Reflog) => self.open_reflog(),
            None => {}
        }
        if let Some(then) = commit
            && can_commit
            && !committing
        {
            self.request_commit(then);
        }
        ui.spacing_mut().item_spacing.y = 0.0;
        let avail_h = ui.available_height();
        let divider_h = 10.0;
        let stashes_h = self.scm_stashes_height(avail_h);
        let changes_h = (avail_h - stashes_h - divider_h).max(80.0);
        let width = ui.available_width();
        ui.allocate_ui_with_layout(
            vec2(width, changes_h),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                ui.set_min_size(vec2(width, changes_h));
                self.changes_ui(ui, &repo);
            },
        );
        ui.add_space(2.0);
        ui.add(egui::Separator::default().spacing(6.0));
        ui.add_space(2.0);
        self.scm_stashes_ui(ui, &repo);
    }
}
