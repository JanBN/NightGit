//! "Work in progress": everything unfinished across all listed repositories.
use crate::app::{App, repo_name};
use crate::git::{self, Unfinished, WorkSummary};
use crate::theme::{Radius, Space, TextSize};
use crate::ui::fonts::semibold;
use crate::ui::jobs::Data;
use crate::ui::nav::Page;
use crate::ui::widgets::{self, Pointer as _};
use egui::{Color32, FontId, RichText, Sense, pos2, vec2};
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

const ROW: f32 = 24.0;
const HEADER: f32 = 30.0;

pub struct Work {
    generation: u64,
    open: bool,
    loading: bool,
    data: Vec<(PathBuf, Result<WorkSummary, String>)>,
}

impl Work {
    pub fn accept(&mut self, generation: u64, data: Vec<(PathBuf, Result<WorkSummary, String>)>) {
        if self.generation == generation {
            self.loading = false;
            self.data = data;
        }
    }
}

/// One line below a repository.
struct Item {
    text: String,
    detail: String,
    color: Color32,
    go: Option<Page>,
}

fn age(timestamp: i64) -> String {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
    let secs = (now - timestamp).max(0);
    match secs {
        0..3600 => "just now".into(),
        3600..86_400 => format!("{}h ago", secs / 3600),
        86_400..1_209_600 => format!("{}d ago", secs / 86_400),
        1_209_600..5_184_000 => format!("{}w ago", secs / 604_800),
        _ => format!("{}mo ago", secs / 2_592_000),
    }
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

impl App {
    pub(crate) fn open_work(&mut self) {
        if self.repos.is_empty() {
            return;
        }
        let mut repos: Vec<PathBuf> = self.repos.keys().cloned().collect();
        repos.sort();
        let generation = self.id();
        self.work = Some(Work { generation, open: true, loading: true, data: Vec::new() });
        self.jobs.load(generation, move || {
            let per_thread = repos.len().div_ceil(6).max(1);
            let data = std::thread::scope(|s| {
                let workers: Vec<_> = repos
                    .chunks(per_thread)
                    .map(|chunk| {
                        s.spawn(move || {
                            chunk.iter().map(|r| (r.clone(), git::work_summary(r))).collect::<Vec<_>>()
                        })
                    })
                    .collect();
                workers.into_iter().flat_map(|w| w.join().unwrap_or_default()).collect()
            });
            Data::Work(data)
        });
    }

    pub(crate) fn work_ui(&mut self, ctx: &egui::Context) {
        let Some(work) = &self.work else {
            return;
        };
        if !work.open {
            return;
        }
        let p = if ctx.global_style().visuals.dark_mode { crate::theme::DARK } else { crate::theme::LIGHT };
        // (repo, header detail, lines)
        let mut entries: Vec<(PathBuf, String, Vec<Item>)> = Vec::new();
        let mut paths: Vec<&PathBuf> = self.repos.keys().collect();
        paths.sort_by_key(|r| (repo_name(r).to_lowercase(), (*r).clone()));
        for repo in paths {
            let state = &self.repos[repo];
            let mut items = Vec::new();
            let mut branch = String::new();
            if let Some(status) = &state.status {
                branch = status.branch.clone();
                let n = status.change_count();
                if n > 0 {
                    let conflicts = status.unstaged.iter().filter(|c| c.kind == crate::model::ChangeKind::Conflicted).count();
                    let detail = if conflicts > 0 { format!("{conflicts} in conflict") } else { String::new() };
                    items.push(Item {
                        text: plural(n, "uncommitted change", "uncommitted changes"),
                        detail,
                        color: p.modified,
                        go: None,
                    });
                }
            }
            if let Some(operation) = state.operation {
                items.push(Item {
                    text: format!("{operation} in progress"),
                    detail: String::new(),
                    color: p.conflict,
                    go: None,
                });
            }
            if let Some((_, Ok(summary))) = work.data.iter().find(|(r, _)| r == repo) {
                if summary.stashes > 0 {
                    items.push(Item {
                        text: plural(summary.stashes, "stash", "stashes"),
                        detail: String::new(),
                        color: p.text,
                        go: Some(Page::Stashes),
                    });
                }
                for b in &summary.branches {
                    let (what, color) = match b.kind {
                        Unfinished::Unpushed(n) => (format!("↑{n} not pushed"), p.added),
                        Unfinished::NoUpstream => ("never published".to_string(), p.accent),
                        Unfinished::Gone => ("remote branch deleted".to_string(), p.deleted),
                    };
                    items.push(Item {
                        text: format!("{}  ·  {what}", b.name),
                        detail: format!("{}  ·  {}", age(b.timestamp), b.subject),
                        color,
                        go: Some(Page::Branches),
                    });
                }
            }
            if !items.is_empty() {
                entries.push((repo.clone(), branch, items));
            }
        }

        let mut open = true;
        let mut refresh = false;
        let mut chosen: Option<(PathBuf, Option<Page>)> = None;
        egui::Window::new("Work in progress")
            .id(egui::Id::new("work-window"))
            .open(&mut open)
            .collapsible(false)
            .default_size(vec2(620.0, 460.0))
            .anchor(egui::Align2::CENTER_CENTER, vec2(0.0, 0.0))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    if work.loading {
                        ui.spinner();
                        ui.label("Reading branches and stashes…");
                    } else {
                        let text = if entries.is_empty() {
                            "Nothing unfinished.".to_string()
                        } else {
                            format!(
                                "{} of {} repositories have unfinished work",
                                entries.len(),
                                self.repos.len()
                            )
                        };
                        ui.label(text);
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        refresh = ui.button("Refresh").clicked();
                    });
                });
                ui.label(RichText::new("Click a line to open it.").small().color(p.text_dim));
                ui.add_space(Space::XS);
                ui.spacing_mut().item_spacing.y = 0.0;
                egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                    for (repo, branch, items) in &entries {
                        let (rect, response) =
                            ui.allocate_exact_size(vec2(ui.available_width(), HEADER), Sense::click());
                        let response = response.pointer();
                        if response.hovered() {
                            ui.painter().rect_filled(rect, Radius::MD, p.hover);
                        }
                        widgets::text_line(
                            ui.painter(),
                            pos2(rect.left() + 8.0, rect.center().y + 3.0),
                            rect.width() - 16.0,
                            &[
                                (&repo_name(repo), semibold(TextSize::MD), p.text),
                                ("   ", FontId::proportional(TextSize::SM), p.text_dim),
                                (branch, FontId::proportional(TextSize::SM), p.text_dim),
                            ],
                        );
                        if response.on_hover_text(repo.display().to_string()).clicked() {
                            chosen = Some((repo.clone(), None));
                        }
                        for item in items {
                            let (rect, response) =
                                ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::click());
                            let response = response.pointer();
                            if response.hovered() {
                                ui.painter().rect_filled(rect, Radius::MD, p.hover);
                            }
                            ui.painter().circle_filled(pos2(rect.left() + 18.0, rect.center().y), 3.5, item.color);
                            widgets::text_line(
                                ui.painter(),
                                pos2(rect.left() + 30.0, rect.center().y),
                                rect.width() - 38.0,
                                &[
                                    (&item.text, FontId::proportional(TextSize::SM), p.text),
                                    ("   ", FontId::proportional(TextSize::SM), p.text_dim),
                                    (&item.detail, FontId::proportional(TextSize::SM), p.text_dim),
                                ],
                            );
                            if response.clicked() {
                                chosen = Some((repo.clone(), item.go));
                            }
                        }
                        ui.add_space(Space::SM);
                    }
                });
            });
        if let Some(work) = &mut self.work {
            work.open = open;
        }
        if refresh {
            self.open_work();
        }
        if let Some((repo, page)) = chosen {
            self.select(ctx, repo);
            if let Some(page) = page {
                self.go(page);
            }
        }
    }
}
