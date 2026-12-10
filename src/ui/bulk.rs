//! "Fetch all" / "Pull all" across the sidebar, with a per-repository summary.
use crate::ui::widgets::Pointer as _;
use crate::theme::{Radius, Space, TextSize};
use crate::app::{App, repo_name};
use crate::git::{BulkOp, BulkResult, PullOutcome};
use crate::theme::Palette;
use crate::ui::fonts::semibold;
use crate::ui::jobs::Op;
use crate::ui::widgets;
use egui::{Color32, FontId, RichText, Sense, pos2, vec2};
use std::path::PathBuf;

const ROW: f32 = 40.0;

#[derive(Clone, Copy, PartialEq)]
enum Tone {
    Waiting,
    Quiet,
    Good,
    Warn,
    Bad,
}

struct Line {
    repo: PathBuf,
    tone: Tone,
    text: String,
}

pub struct Bulk {
    run: u64,
    op: BulkOp,
    lines: Vec<Line>,
    pub open: bool,
}

impl Bulk {
    fn pending(&self) -> usize {
        self.lines.iter().filter(|l| l.tone == Tone::Waiting).count()
    }

    pub fn running(&self) -> bool {
        self.pending() > 0
    }

    pub fn progress(&self) -> (usize, usize) {
        let total = self.lines.len();
        (total.saturating_sub(self.pending()), total)
    }

    pub fn op(&self) -> BulkOp {
        self.op
    }
}

fn describe(outcome: &Result<Option<PullOutcome>, String>) -> (Tone, String) {
    match outcome {
        Ok(None) => (Tone::Good, "Fetched".into()),
        Ok(Some(PullOutcome::UpToDate)) => (Tone::Quiet, "Already up to date".into()),
        Ok(Some(PullOutcome::Updated(n))) => (Tone::Good, format!("Updated by {n} commit(s)")),
        Ok(Some(PullOutcome::Diverged { ahead, behind })) => (
            Tone::Warn,
            format!("Diverged (↑{ahead} ↓{behind}): merge or rebase by hand"),
        ),
        Ok(Some(PullOutcome::NoUpstream)) => (Tone::Quiet, "No upstream branch".into()),
        Ok(Some(PullOutcome::Busy(op))) => {
            (Tone::Warn, format!("Fetched only: {op} in progress"))
        }
        Err(e) => (Tone::Bad, e.trim().to_owned()),
    }
}

impl App {
    pub(crate) fn start_bulk(&mut self, op: BulkOp) {
        self.start_bulk_inner(op, true);
    }

    pub(crate) fn start_bulk_background(&mut self, op: BulkOp) {
        self.start_bulk_inner(op, false);
    }

    fn start_bulk_inner(&mut self, op: BulkOp, open: bool) {
        if self.bulk.as_ref().is_some_and(Bulk::running) {
            if open && let Some(bulk) = &mut self.bulk {
                bulk.open = true;
            }
            return;
        }
        let marker = match op {
            BulkOp::Fetch => Op::Fetch,
            BulkOp::PullFfOnly => Op::Pull,
        };
        let mut paths: Vec<PathBuf> = self.repos.keys().cloned().collect();
        paths.sort_by_key(|p| (repo_name(p).to_lowercase(), p.clone()));
        let mut run_on = Vec::new();
        let mut lines = Vec::new();
        for repo in paths {
            let Some(state) = self.repos.get_mut(&repo) else {
                continue;
            };
            let (tone, text) = if state.error.is_some() {
                (Tone::Quiet, "Skipped: repository unavailable")
            } else if !state.allows(&marker) || state.queued > 0 {
                (Tone::Warn, "Skipped: another operation is running")
            } else {
                // Blocks conflicting operations until the result arrives.
                if marker.is_remote_only() {
                    state.net = Some(marker.clone());
                } else {
                    state.task = Some(marker.clone());
                }
                run_on.push(repo.clone());
                (Tone::Waiting, "Waiting…")
            };
            lines.push(Line { repo, tone, text: text.into() });
        }
        let run = self.id();
        self.bulk = Some(Bulk { run, op, lines, open });
        self.jobs.bulk(run, run_on, op);
    }

    pub(crate) fn on_bulk(&mut self, run: u64, result: BulkResult) {
        let Some(bulk) = &mut self.bulk else {
            return;
        };
        if bulk.run != run {
            return;
        }
        let (tone, text) = describe(&result.outcome);
        if let Some(line) = bulk.lines.iter_mut().find(|l| l.repo == result.repo) {
            line.tone = tone;
            line.text = text;
        }
        if let Some(state) = self.repos.get_mut(&result.repo) {
            match bulk.op {
                BulkOp::Fetch => state.net = None,
                BulkOp::PullFfOnly => state.task = None,
            }
        }
        // Problems first once everything is in.
        if !bulk.running() {
            bulk.lines.sort_by_key(|l| match l.tone {
                Tone::Bad => 0,
                Tone::Warn => 1,
                Tone::Good => 2,
                _ => 3,
            });
        }
        let repo = result.repo;
        self.request_status(&repo);
        if self.selected() == Some(&repo) {
            self.reload_history();
            self.reload_page();
            self.refresh_overlay();
        }
    }

    pub(crate) fn bulk_ui(&mut self, ctx: &egui::Context) {
        let Some(bulk) = &mut self.bulk else {
            return;
        };
        if !bulk.open {
            return;
        }
        let title = match bulk.op {
            BulkOp::Fetch => "Fetch all repositories",
            BulkOp::PullFfOnly => "Pull all (fast-forward only)",
        };
        let mut open = true;
        let pending = bulk.pending();
        let mut chosen = None;
        egui::Window::new(title)
            .id(egui::Id::unique("bulk"))
            .open(&mut open)
            .collapsible(false)
            .default_size(vec2(520.0, 380.0))
            .anchor(egui::Align2::CENTER_CENTER, vec2(0.0, 0.0))
            .show(ctx, |ui| {
                let p = Palette::of(ui);
                let total = bulk.lines.len();
                let count = |tone| bulk.lines.iter().filter(|l| l.tone == tone).count();
                ui.horizontal(|ui| {
                    if pending > 0 {
                        ui.spinner();
                        ui.label(format!("{} of {total} done", total - pending));
                    } else {
                        let summary = format!(
                            "{total} repositories  ·  {} failed  ·  {} need attention",
                            count(Tone::Bad),
                            count(Tone::Warn)
                        );
                        ui.label(summary);
                    }
                });
                ui.label(
                    RichText::new("Click a repository to open it.").small().color(p.text_dim),
                );
                ui.add_space(Space::XS);
                ui.spacing_mut().item_spacing.y = 0.0;
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show_rows(ui, ROW, total, |ui, range| {
                        for line in &bulk.lines[range] {
                            let (rect, response) = ui.allocate_exact_size(
                                vec2(ui.available_width(), ROW),
                                Sense::click(),
                            );
                            let response = response.pointer();
                            if response.hovered() {
                                ui.painter().rect_filled(rect, Radius::MD, p.hover);
                            }
                            let color: Color32 = match line.tone {
                                Tone::Waiting | Tone::Quiet => p.text_dim,
                                Tone::Good => p.added,
                                Tone::Warn => p.modified,
                                Tone::Bad => p.deleted,
                            };
                            let dot = pos2(rect.left() + 11.0, rect.top() + 13.0);
                            ui.painter().circle_filled(dot, 4.0, color);
                            let left = rect.left() + 24.0;
                            let name = repo_name(&line.repo);
                            widgets::text_line(
                                ui.painter(),
                                pos2(left, rect.top() + 13.0),
                                rect.right() - left,
                                &[(&name, semibold(TextSize::MD), p.text)],
                            );
                            let first = line.text.lines().last().unwrap_or("");
                            widgets::text_line(
                                ui.painter(),
                                pos2(left, rect.bottom() - 11.0),
                                rect.right() - left,
                                &[(first, FontId::proportional(TextSize::SM), color)],
                            );
                            let tip = format!("{}\n{}", line.repo.display(), line.text);
                            if response.on_hover_text(tip).clicked() {
                                chosen = Some(line.repo.clone());
                            }
                        }
                    });
            });
        bulk.open = open;
        if let Some(repo) = chosen {
            self.select(ctx, repo);
        }
    }
}
