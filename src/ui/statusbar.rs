//! VS Code-style bottom status bar.
use crate::app::{App, repo_name};
use crate::model::ChangeKind;
use crate::theme::Palette;
use crate::git::BulkOp;
use crate::ui::jobs::Op;
use crate::ui::nav::Page;
use egui::{CursorIcon, FontId, RichText, Ui, vec2};

impl App {
    pub(crate) fn status_bar_ui(&mut self, ui: &mut Ui) {
        let p = Palette::of(ui);
        let selected = self.selected().cloned();
        let state = selected.as_ref().and_then(|r| self.repos.get(r));

        let mut switch_branch = false;
        let mut run_op: Option<Op> = None;
        let mut open_conflicts = false;
        let mut go_graph = false;
        let mut bulk_fetch = false;

        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing = vec2(4.0, 0.0);

            if let (Some(_repo), Some(state)) = (&selected, state) {
                if let Some(status) = &state.status {
                    let branch_label = if status.detached {
                        format!("detached: {}", status.branch)
                    } else {
                        format!("branch: {}", status.branch)
                    };
                    if bar_button(ui, &branch_label, p.text, "Switch branch (Ctrl+Shift+B)").clicked() {
                        switch_branch = true;
                    }

                    // Sync / Publish / Network status.
                    if let Some(net) = &state.net {
                        ui.add_space(2.0);
                        ui.add(egui::Spinner::new().size(11.0));
                        ui.label(
                            RichText::new(op_label(net))
                                .font(FontId::proportional(11.5))
                                .color(p.text_dim),
                        );
                    } else if status.upstream.is_none()
                        && !status.detached
                        && !status.head.is_empty()
                    {
                        if bar_button(
                            ui,
                            "Publish",
                            p.accent,
                            "Push and set upstream branch",
                        )
                        .clicked()
                            && state.allows(&Op::Push)
                        {
                            run_op = Some(Op::Push);
                        }
                    } else if status.upstream.is_some() {
                        let sync_text = match (status.ahead, status.behind) {
                            (0, 0) => "Sync".to_owned(),
                            (a, 0) => format!("↑{a}"),
                            (0, b) => format!("↓{b}"),
                            (a, b) => format!("↑{a} ↓{b}"),
                        };
                        let color = if status.ahead > 0 || status.behind > 0 {
                            p.accent
                        } else {
                            p.text_dim
                        };
                        let tip = format!(
                            "Sync changes (pull then push)\nAhead: {}, Behind: {}",
                            status.ahead, status.behind
                        );
                        if bar_button(ui, &sync_text, color, &tip).clicked()
                            && state.allows(&Op::Sync)
                        {
                            run_op = Some(Op::Sync);
                        }
                    }

                    // Active git operation / conflicts.
                    let conflicts = status
                        .unstaged
                        .iter()
                        .filter(|c| c.kind == ChangeKind::Conflicted)
                        .count();
                    if state.operation.is_some() || conflicts > 0 {
                        let text = match (state.operation, conflicts) {
                            (Some(op), 0) => op.to_owned(),
                            (Some(op), n) => format!("{op} · {n} conflict(s)"),
                            (None, n) => format!("{n} conflict(s)"),
                        };
                        let color = if conflicts > 0 { p.conflict } else { p.modified };
                        let tip = if conflicts > 0 {
                            "Open conflict editor"
                        } else {
                            "View current operation"
                        };
                        if bar_button(ui, &text, color, tip).clicked() {
                            if conflicts > 0 {
                                open_conflicts = true;
                            } else {
                                go_graph = true;
                            }
                        }
                    }

                    // Working tree summary.
                    let staged = status.staged.len();
                    let unstaged = status.unstaged.len();
                    if staged > 0 || unstaged > 0 {
                        let summary = match (staged, unstaged) {
                            (s, 0) => format!("{s} staged"),
                            (0, u) => format!("{u} changed"),
                            (s, u) => format!("{s} staged · {u} changed"),
                        };
                        if bar_button(ui, &summary, p.text_dim, "Show graph & changes").clicked() {
                            go_graph = true;
                        }
                    }
                }

                if let Some(task) = &state.task {
                    ui.add_space(4.0);
                    ui.add(egui::Spinner::new().size(11.0));
                    ui.label(
                        RichText::new(op_label(task))
                            .font(FontId::proportional(11.5))
                            .color(p.text_dim),
                    );
                }
            }

            if self.cloning > 0 || self.scanning > 0 {
                ui.add_space(4.0);
                ui.add(egui::Spinner::new().size(11.0));
                let msg = if self.cloning > 0 { "Cloning…" } else { "Scanning…" };
                ui.label(
                    RichText::new(msg)
                        .font(FontId::proportional(11.5))
                        .color(p.text_dim),
                );
            }

            // Right-aligned status items.
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing = vec2(8.0, 0.0);

                ui.label(
                    RichText::new("Ctrl+B Sidebars  ·  Ctrl+P Repos")
                        .font(FontId::proportional(11.0))
                        .color(p.text_dim),
                );

                if self.repos.len() > 1
                    && bar_button(ui, "Fetch all", p.text_dim, "Fetch all repositories").clicked()
                {
                    bulk_fetch = true;
                }

                if let Some(repo) = &selected {
                    if self.view.log_loaded {
                        ui.label(
                            RichText::new(format!("{} commits", self.view.commits.len()))
                                .font(FontId::proportional(11.0))
                                .color(p.text_dim),
                        );
                    }
                    ui.label(
                        RichText::new(repo_name(repo))
                            .font(FontId::proportional(11.5))
                            .color(p.text),
                    )
                    .on_hover_text(repo.display().to_string());
                } else {
                    ui.label(
                        RichText::new(format!("{} repositories", self.repos.len()))
                            .font(FontId::proportional(11.0))
                            .color(p.text_dim),
                    );
                }
            });
        });

        if switch_branch {
            self.open_switcher();
        }
        if let (Some(repo), Some(op)) = (selected, run_op) {
            self.run_op(repo, op);
        }
        if open_conflicts {
            self.open_conflicts(None);
        } else if go_graph {
            self.go(Page::Graph);
        }
        if bulk_fetch {
            self.start_bulk(BulkOp::Fetch);
        }
    }
}

fn bar_button(ui: &mut Ui, text: &str, color: egui::Color32, tip: &str) -> egui::Response {
    ui.add(
        egui::Button::new(RichText::new(text).font(FontId::proportional(11.5)).color(color))
            .frame_when_inactive(false)
            .corner_radius(3.0),
    )
    .on_hover_cursor(CursorIcon::PointingHand)
    .on_hover_text(tip)
}

fn op_label(op: &Op) -> &'static str {
    match op {
        Op::Fetch => "Fetching…",
        Op::Pull | Op::PullRebase => "Pulling…",
        Op::Push | Op::ForcePush | Op::Publish { .. } | Op::PushTags(_) => "Pushing…",
        Op::Sync => "Syncing…",
        Op::Commit { .. } => "Committing…",
        Op::Checkout(_) | Op::CheckoutCarry(_) => "Checking out…",
        Op::Merge { .. } => "Merging…",
        Op::Rebase(_) => "Rebasing…",
        Op::CherryPick(_) => "Cherry-picking…",
        Op::Revert(_) => "Reverting…",
        Op::Continue => "Continuing…",
        Op::Skip => "Skipping…",
        Op::Abort => "Aborting…",
        _ => "Working…",
    }
}
