//! VS Code-style bottom status bar.
use crate::theme::{Radius, Space, TextSize};
use crate::app::{App, repo_name};
use crate::model::ChangeKind;
use crate::theme::Palette;
use crate::git::BulkOp;
use crate::ui::jobs::Op;
use crate::ui::nav::Page;
use crate::ui::widgets::{self, Icon};
use egui::{Color32, CursorIcon, FontId, Rect, RichText, Sense, Ui, pos2, vec2};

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
        let mut open_bulk = false;
        let mut toggle_console = false;

        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing = vec2(4.0, 0.0);

            if let (Some(_repo), Some(state)) = (&selected, state) {
                if let Some(status) = &state.status {
                    let branch_label = if status.detached {
                        format!("detached: {}", status.branch)
                    } else {
                        status.branch.clone()
                    };
                    if bar_button(
                        ui,
                        Icon::Branch,
                        &branch_label,
                        p.text,
                        "Switch branch (Ctrl+Shift+B)",
                    )
                    .clicked()
                    {
                        switch_branch = true;
                    }

                    // Sync / Publish / Network status.
                    if let Some(net) = &state.net {
                        ui.add_space(2.0);
                        ui.add(egui::Spinner::new().size(11.0));
                        ui.label(
                            RichText::new(op_label(net))
                                .font(FontId::proportional(TextSize::SM))
                                .color(p.statusbar_text),
                        );
                    } else if status.upstream.is_none()
                        && !status.detached
                        && !status.head.is_empty()
                    {
                        if bar_button(
                            ui,
                            Icon::Publish,
                            "Publish",
                            p.added,
                            "Publish branch (push and set upstream)",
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
                        let color = if status.ahead > 0 {
                            p.added
                        } else if status.behind > 0 {
                            p.accent
                        } else {
                            p.statusbar_text
                        };
                        let tip = format!(
                            "Sync changes (pull then push)\nAhead: {}, Behind: {}",
                            status.ahead, status.behind
                        );
                        if bar_button(ui, Icon::Refresh, &sync_text, color, &tip).clicked()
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
                        let icon = if conflicts > 0 { Icon::Warning } else { Icon::Refresh };
                        if bar_button(ui, icon, &text, color, tip).clicked() {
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
                        if bar_button(
                            ui,
                            Icon::Changes,
                            &summary,
                            p.statusbar_text,
                            "Show graph & changes",
                        )
                        .clicked()
                        {
                            go_graph = true;
                        }
                    }
                }

                if let Some(task) = &state.task {
                    ui.add_space(Space::XS);
                    ui.add(egui::Spinner::new().size(11.0));
                    ui.label(
                        RichText::new(op_label(task))
                            .font(FontId::proportional(TextSize::SM))
                            .color(p.statusbar_text),
                    );
                }
            }

            if self.cloning > 0 || self.scanning > 0 {
                ui.add_space(Space::XS);
                ui.add(egui::Spinner::new().size(11.0));
                let msg = if self.cloning > 0 { "Cloning…" } else { "Scanning…" };
                ui.label(
                    RichText::new(msg)
                        .font(FontId::proportional(TextSize::SM))
                        .color(p.statusbar_text),
                );
            }

            // Right-aligned status items.
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing = vec2(8.0, 0.0);

                let err_count = self.console.error_count();
                let (console_label, console_col) = if err_count > 0 {
                    (format!("Console ({err_count})"), p.deleted)
                } else {
                    ("Console".to_string(), if self.console.open { p.accent } else { p.statusbar_text })
                };
                if bar_button(
                    ui,
                    Icon::Terminal,
                    &console_label,
                    console_col,
                    "Toggle Git Activity Console",
                )
                .clicked()
                {
                    toggle_console = true;
                }

                ui.label(
                    RichText::new("Ctrl+B Sidebars  ·  Ctrl+P Files")
                        .font(FontId::proportional(TextSize::XS))
                        .color(p.statusbar_text),
                );

                if let Some(bulk) = &self.bulk
                    && bulk.running()
                {
                    let (done, total) = bulk.progress();
                    let label = match bulk.op() {
                        BulkOp::Fetch => format!("Fetch all {done}/{total}"),
                        BulkOp::PullFfOnly => format!("Pull all {done}/{total}"),
                    };
                    let res = ui
                        .horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 4.0;
                            ui.add(egui::Spinner::new().size(11.0));
                            ui.add(
                                egui::Label::new(
                                    RichText::new(label)
                                        .font(FontId::proportional(TextSize::SM))
                                        .color(p.statusbar_text),
                                )
                                .sense(egui::Sense::click()),
                            )
                        })
                        .inner
                        .on_hover_text("Click to show progress details");
                    if res.clicked() {
                        open_bulk = true;
                    }
                } else if self.repos.len() > 1
                    && bar_button(ui, Icon::Fetch, "Fetch all", p.statusbar_text, "Fetch all repositories")
                        .clicked()
                {
                    bulk_fetch = true;
                }

                if let Some(repo) = &selected {
                    if self.view.log_loaded {
                        bar_label(
                            ui,
                            Icon::Commit,
                            &format!("{} commits", self.view.commits.len()),
                            11.0,
                            p.statusbar_text,
                        );
                    }
                    bar_label(ui, Icon::Folder, &repo_name(repo), 11.5, p.text)
                        .on_hover_text(repo.display().to_string());
                } else {
                    bar_label(
                        ui,
                        Icon::Folder,
                        &format!("{} repositories", self.repos.len()),
                        11.0,
                        p.statusbar_text,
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
        if open_bulk && let Some(bulk) = &mut self.bulk {
            bulk.open = true;
        }
        if bulk_fetch {
            self.start_bulk(BulkOp::Fetch);
        }
        if toggle_console {
            self.console.open = !self.console.open;
        }
    }
}

fn bar_button(
    ui: &mut Ui,
    icon: Icon,
    text: &str,
    color: Color32,
    tip: &str,
) -> egui::Response {
    let response = bar_item(ui, icon, text, 11.5, color, vec2(5.0, 2.0), true);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, text));
    response
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text(tip)
}

fn bar_label(
    ui: &mut Ui,
    icon: Icon,
    text: &str,
    font_size: f32,
    color: Color32,
) -> egui::Response {
    bar_item(ui, icon, text, font_size, color, vec2(2.0, 2.0), false)
}

fn bar_item(
    ui: &mut Ui,
    icon: Icon,
    text: &str,
    font_size: f32,
    color: Color32,
    pad: egui::Vec2,
    clickable: bool,
) -> egui::Response {
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_owned(), FontId::proportional(font_size), color);
    let icon_box = 14.0;
    let gap = 4.0;
    let size = vec2(
        pad.x * 2.0 + icon_box + gap + galley.size().x,
        galley.size().y.max(icon_box) + pad.y * 2.0,
    );
    let sense = if clickable { Sense::click() } else { Sense::hover() };
    let (rect, response) = ui.allocate_exact_size(size, sense);
    if clickable && (response.hovered() || response.has_focus()) {
        let visuals = ui.style().interact(&response);
        ui.painter().rect_filled(rect, Radius::SM, visuals.weak_bg_fill);
    }
    let icon_rect = Rect::from_center_size(
        pos2(rect.left() + pad.x + icon_box / 2.0, rect.center().y),
        vec2(icon_box, icon_box),
    );
    widgets::paint_icon(ui.painter(), icon_rect, icon, color);
    let text_pos = pos2(
        rect.left() + pad.x + icon_box + gap,
        rect.center().y - galley.size().y / 2.0,
    );
    ui.painter().galley(text_pos, galley, color);
    response
}

fn op_label(op: &Op) -> &'static str {
    match op {
        Op::Fetch | Op::AutoFetch => "Fetching…",
        Op::Pull | Op::PullRebase | Op::PullBranch { .. } => "Pulling…",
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
