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
    pub merge_base: bool,
    pub result: Slot<Comparison>,
}

impl Default for CompareState {
    fn default() -> Self {
        CompareState {
            left: String::new(),
            right: String::new(),
            merge_base: true,
            result: Slot::default(),
        }
    }
}

fn ref_combo(ui: &mut egui::Ui, salt: &str, value: &mut String, refs: &[&str]) -> bool {
    let mut changed = false;
    egui::ComboBox::from_id_salt(salt)
        .width(210.0)
        .height(420.0)
        .truncate()
        .selected_text(if value.is_empty() { "Choose…" } else { short(value) })
        .show_ui(ui, |ui| {
            for &name in std::iter::once(&"HEAD").chain(refs) {
                changed |= ui.selectable_value(value, name.to_owned(), name).changed();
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
        let refs: Vec<&str> = self.view.branches.iter().map(|b| b.name.as_str()).collect();
        let c = &mut self.view.compare;
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("Base").color(p.text_dim));
            changed |= ref_combo(ui, "compare-left", &mut c.left, &refs);
            if ui.button("⇄").on_hover_text("Swap").clicked() {
                std::mem::swap(&mut c.left, &mut c.right);
                changed = true;
            }
            ui.label(RichText::new("Compare").color(p.text_dim));
            changed |= ref_combo(ui, "compare-right", &mut c.right, &refs);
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
                            if response.on_hover_text(&file.path).clicked() {
                                open = Some(file.clone());
                            }
                        }
                    });
            });
        });
        if let Some(file) = open {
            let base = result.merge_base.clone().filter(|_| merge_base).unwrap_or(left);
            self.open_readonly(file, git::DiffSource::Range(base, right));
        }
    }
}
