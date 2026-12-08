//! Compare two refs: commits on either side and the changed files.
use crate::app::App;
use crate::git::{self, Comparison};
use crate::model::Commit;
use crate::theme::Palette;
use crate::ui::fonts::semibold;
use crate::ui::jobs::{Data, short};
use crate::ui::nav::{OverlayKind, Page, Slot, slot_content};
use crate::ui::widgets;
use egui::{FontId, RichText, Sense, pos2, vec2};

const COMMIT_ROW: f32 = 40.0;
const FILE_ROW: f32 = 25.0;

pub struct CompareState {
    pub left: String,
    pub right: String,
    pub left_query: String,
    pub right_query: String,
    pub merge_base: bool,
    pub result: Slot<Comparison>,
}

impl Default for CompareState {
    fn default() -> Self {
        CompareState {
            left: String::new(),
            right: String::new(),
            left_query: String::new(),
            right_query: String::new(),
            merge_base: true,
            result: Slot::default(),
        }
    }
}

fn ref_picker(
    ui: &mut egui::Ui,
    salt: &str,
    value: &mut String,
    query: &mut String,
    refs: &[(&str, bool)],
) -> bool {
    let p = Palette::of(ui);
    let mut changed = false;
    let display = if value.is_empty() {
        "Choose…".to_owned()
    } else {
        format!("{}  ▾", short(value))
    };
    let btn = ui
        .add(
            egui::Button::new(widgets::elided(190.0, &[(&display, FontId::proportional(13.0), p.text)]))
                .min_size(vec2(210.0, 26.0)),
        )
        .on_hover_text(if value.is_empty() { "Choose a branch" } else { value.as_str() });
    let just_opened = btn.clicked();
    if just_opened {
        query.clear();
    }

    egui::Popup::menu(&btn)
        .id(egui::Id::unique(salt))
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| {
            ui.set_width(340.0);
            let edit = ui.add(
                egui::TextEdit::singleline(query)
                    .hint_text("Type to filter branches…")
                    .desired_width(f32::INFINITY)
                    .margin(egui::Margin::symmetric(8, 5)),
            );
            if just_opened {
                edit.request_focus();
            }
            let needle = query.trim().to_lowercase();
            let mut matches: Vec<(&str, bool)> = std::iter::once(("HEAD", false))
                .chain(refs.iter().copied())
                .filter(|(name, _)| needle.is_empty() || name.to_lowercase().contains(&needle))
                .collect();
            // Keep "HEAD" first only when no filter, or sort favorites before non-favorites.
            matches.sort_by_key(|&(name, fav)| (!fav, name != "HEAD"));

            let enter = edit.has_focus()
                && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter));
            if enter && let Some(&(first, _)) = matches.first() {
                *value = first.to_owned();
                changed = true;
                ui.close();
            }

            ui.add_space(4.0);
            egui::ScrollArea::vertical()
                .id_salt((salt, "scroll"))
                .max_height(340.0)
                .auto_shrink([false, false])
                .show_rows(ui, 24.0, matches.len(), |ui, range| {
                    for &(name, fav) in &matches[range] {
                        let selected = *value == name;
                        let label = if fav { format!("★ {name}") } else { name.to_owned() };
                        if ui.selectable_label(selected, label).clicked() {
                            *value = name.to_owned();
                            changed = true;
                            ui.close();
                        }
                    }
                });
            if matches.is_empty() {
                ui.weak("No matching branches");
            }
        });
    changed
}

fn commit_row(ui: &mut egui::Ui, c: &Commit) {
    let p = Palette::of(ui);
    let (rect, response) = widgets::list_row(ui, COMMIT_ROW, false);
    let width = rect.width() - 20.0;
    widgets::text_line(
        ui.painter(),
        pos2(rect.left() + 10.0, rect.top() + 12.0),
        width,
        &[(&c.subject, FontId::proportional(13.0), p.text)],
    );
    let hash = c.hash.get(..8).unwrap_or(&c.hash);
    let meta = format!("   {}  ·  {}", c.author, c.date);
    widgets::text_line(
        ui.painter(),
        pos2(rect.left() + 10.0, rect.bottom() - 11.0),
        width,
        &[
            (hash, FontId::monospace(11.0), p.text_dim),
            (&meta, FontId::proportional(11.5), p.text_dim),
        ],
    );
    response.context_menu(|ui| {
        if ui.button("Copy hash").clicked() {
            ui.ctx().copy_text(c.hash.clone());
            ui.close();
        }
    });
}

impl App {
    /// Compare `other` against the checked out branch.
    pub(crate) fn compare_with_current(&mut self, other: String) {
        let current = self
            .selected_status()
            .filter(|s| !s.detached)
            .map_or_else(|| "HEAD".to_owned(), |s| s.branch.clone());
        self.view.compare.left = current;
        self.view.compare.right = other;
        self.view.compare.result = Slot::default();
        self.go(Page::Compare);
    }

    pub(crate) fn request_comparison(&mut self) {
        let Some(repo) = self.selected().cloned() else {
            return;
        };
        if self.view.compare.left.is_empty()
            && let Some(s) = self.selected_status()
        {
            self.view.compare.left = if s.detached { "HEAD".into() } else { s.branch.clone() };
        }
        let c = &self.view.compare;
        if c.left.is_empty() || c.right.is_empty() {
            return;
        }
        let (left, right, merge_base) = (c.left.clone(), c.right.clone(), c.merge_base);
        let id = self.id();
        self.view.compare.result.start(id);
        self.jobs
            .load(id, move || Data::Comparison(git::compare(&repo, &left, &right, merge_base)));
    }

    pub(crate) fn compare_ui(&mut self, ui: &mut egui::Ui) {
        let p = Palette::of(ui);
        let loading = self.view.compare.result.loading;
        widgets::page_header(ui, "Compare", loading, |_| {});
        let mut changed = false;
        let repo = self.selected().cloned();
        let refs: Vec<(&str, bool)> = self
            .view
            .branches
            .iter()
            .map(|b| {
                let fav = repo
                    .as_ref()
                    .is_some_and(|r| self.settings.is_favorite_branch(r, &b.name));
                (b.name.as_str(), fav)
            })
            .collect();
        let c = &mut self.view.compare;
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("Base").color(p.text_dim));
            changed |= ref_picker(ui, "compare-left", &mut c.left, &mut c.left_query, &refs);
            if ui.button("⇄").on_hover_text("Swap").clicked() {
                std::mem::swap(&mut c.left, &mut c.right);
                changed = true;
            }
            ui.label(RichText::new("Compare").color(p.text_dim));
            changed |= ref_picker(ui, "compare-right", &mut c.right, &mut c.right_query, &refs);
            changed |= ui
                .checkbox(&mut c.merge_base, "Since common ancestor")
                .on_hover_text("Only what the compared side changed, like a pull request")
                .changed();
        });
        ui.add_space(8.0);
        if changed {
            self.view.compare.result = Slot::default();
            self.request_comparison();
        }

        let c = &self.view.compare;
        if c.left.is_empty() || c.right.is_empty() {
            widgets::empty_state(ui, "Choose two refs", "Pick a base and a branch to compare.");
            return;
        }
        let (left, right, merge_base) = (c.left.clone(), c.right.clone(), c.merge_base);
        let Some(result) = slot_content(ui, &c.result) else {
            return;
        };
        let mut open = None;
        let mut reveal: Option<String> = None;
        let opened = match self.view.overlay.as_ref().map(|o| &o.kind) {
            Some(OverlayKind::CommitFile { path, .. }) => Some(path.clone()),
            _ => None,
        };
        let height = ui.available_height();
        let width = (ui.available_width() - 12.0) / 2.0;
        ui.horizontal_top(|ui| {
            ui.allocate_ui_with_layout(
                vec2(width, height),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    ui.set_min_size(vec2(width, height));
                    ui.spacing_mut().item_spacing.y = 0.0;
                    egui::ScrollArea::vertical()
                        .id_salt("compare-commits")
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            for (title, commits) in [
                                (format!("Only in {}", short(&right)), &result.only_right),
                                (format!("Only in {}", short(&left)), &result.only_left),
                            ] {
                                ui.label(
                                    RichText::new(format!("{title}  ·  {}", commits.len()))
                                        .font(semibold(12.5))
                                        .color(p.text_dim),
                                );
                                ui.add_space(3.0);
                                for commit in commits {
                                    commit_row(ui, commit);
                                }
                                if commits.is_empty() {
                                    ui.colored_label(p.text_dim, "No commits");
                                }
                                ui.add_space(10.0);
                            }
                        });
                },
            );
            ui.separator();
            ui.vertical(|ui| {
                ui.label(
                    RichText::new(format!("{} changed file(s)", result.files.len()))
                        .font(semibold(12.5))
                        .color(p.text_dim),
                );
                ui.spacing_mut().item_spacing.y = 0.0;
                egui::ScrollArea::vertical()
                    .id_salt("compare-files")
                    .auto_shrink([false, false])
                    .show_rows(ui, FILE_ROW, result.files.len(), |ui, range| {
                        for file in &result.files[range] {
                            let (rect, response) = ui.allocate_exact_size(
                                vec2(ui.available_width(), FILE_ROW),
                                Sense::click(),
                            );
                            if opened.as_ref() == Some(&file.path) {
                                ui.painter().rect_filled(rect, 5.0, p.selected);
                            } else if response.hovered() {
                                ui.painter().rect_filled(rect, 5.0, p.hover);
                            }
                            widgets::file_row(ui, rect, file, 0.0);
                            let response = response.on_hover_text(&file.path);
                            if response.clicked() {
                                open = Some(file.clone());
                            }
                            response.context_menu(|ui| {
                                if ui.button("Open diff").clicked() {
                                    open = Some(file.clone());
                                    ui.close();
                                }
                                ui.separator();
                                if ui.button("Copy path").clicked() {
                                    ui.ctx().copy_text(file.path.clone());
                                    ui.close();
                                }
                                if ui.button("Reveal in File Explorer").clicked() {
                                    reveal = Some(file.path.clone());
                                    ui.close();
                                }
                            });
                        }
                    });
            });
        });
        if let Some(file) = open {
            let base = result.merge_base.clone().filter(|_| merge_base).unwrap_or(left);
            self.open_readonly(file, git::DiffSource::Range(base, right));
        }
        if let Some(path) = reveal
            && let Some(repo) = self.selected().cloned()
        {
            self.jobs.reveal_in_explorer(repo.join(path));
        }
    }
}
