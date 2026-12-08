//! Source control sidebar: branch header, sync buttons and the commit box.
use crate::app::App;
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
                let (label, tip) = if publish {
                    ("Publish", "Push and set the upstream branch".to_owned())
                } else {
                    ("Push", format!("Push {} commit(s)", status.ahead))
                };
                let r = widgets::tool_button(ui, width, Icon::Push, label, status.ahead, busy);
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

        let staged_count = status.staged.len();
        let unstaged_count = status.unstaged.len();
        let subject_len = state.draft.lines().next().map_or(0, |l| l.chars().count());

        if let Some(state) = self.repos.get_mut(&repo) {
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

        if amend != was_amend {
            self.set_amend(&repo, amend);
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
        let avail_h = ui.available_height();
        let stashes_h = self.scm_stashes_height(avail_h);
        let changes_h = (avail_h - stashes_h - 6.0).max(80.0);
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
        ui.separator();
        ui.add_space(2.0);
        self.scm_stashes_ui(ui, &repo);
    }
}
