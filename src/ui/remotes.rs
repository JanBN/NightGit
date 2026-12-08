//! Remotes page.
use crate::app::App;
use crate::git::Remote;
use crate::theme::Palette;
use crate::ui::dialogs::Dialog;
use crate::ui::fonts::semibold;
use crate::ui::jobs::Op;
use crate::ui::nav::slot_content;
use crate::ui::widgets::{self, Icon};
use egui::{FontId, pos2};

const ROW: f32 = 52.0;

enum Action {
    Edit(Remote),
    Remove(String),
    PushTags(String),
}

fn menu(ui: &mut egui::Ui, r: &Remote, out: &mut Option<Action>) {
    ui.set_min_width(190.0);
    let mut item = |ui: &mut egui::Ui, label: &str, action: Action| {
        if ui.button(label).clicked() {
            *out = Some(action);
            ui.close();
        }
    };
    item(ui, "Edit name / URL…", Action::Edit(r.clone()));
    item(ui, "Push all tags…", Action::PushTags(r.name.clone()));
    item(ui, "Remove…", Action::Remove(r.name.clone()));
    ui.separator();
    if ui.button("Copy URL").clicked() {
        ui.ctx().copy_text(r.fetch_url.clone());
        ui.close();
    }
}

impl App {
    pub(crate) fn remotes_ui(&mut self, ui: &mut egui::Ui) {
        let p = Palette::of(ui);
        let Some(repo) = self.selected().cloned() else {
            return;
        };
        let fetch_ready = self.repos.get(&repo).is_some_and(|s| s.allows(&Op::Fetch));
        let loading = self.view.remote_list.loading;
        let (mut add, mut fetch) = (false, false);
        widgets::page_header(ui, "Remotes", loading, |ui| {
            add = ui.button("Add remote…").clicked();
            fetch = ui
                .add_enabled(fetch_ready, egui::Button::new("Fetch all remotes"))
                .clicked();
        });
        if add {
            self.dialog = Some(Dialog::Remote {
                repo: repo.clone(),
                existing: None,
                name: String::new(),
                url: String::new(),
            });
        }
        if fetch {
            self.run_op(repo.clone(), Op::Fetch);
        }

        let mut action = None;
        let Some(list) = slot_content(ui, &self.view.remote_list) else {
            return;
        };
        if list.is_empty() {
            widgets::empty_state(ui, "No remotes", "Add a remote to publish and share branches.");
            return;
        }
        ui.spacing_mut().item_spacing.y = 0.0;
        egui::ScrollArea::vertical()
            .id_salt("remote-list")
            .auto_shrink([false, false])
            .show_rows(ui, ROW, list.len(), |ui, range| {
                for r in &list[range] {
                    let (rect, response) = widgets::list_row(ui, ROW, false);
                    let left = rect.left() + 12.0;
                    let width = rect.width() - 70.0;
                    widgets::text_line(
                        ui.painter(),
                        pos2(left, rect.top() + 17.0),
                        width,
                        &[(&r.name, semibold(13.5), p.text)],
                    );
                    let url = if r.push_url == r.fetch_url {
                        r.fetch_url.clone()
                    } else {
                        format!("fetch {}    push {}", r.fetch_url, r.push_url)
                    };
                    widgets::text_line(
                        ui.painter(),
                        pos2(left, rect.bottom() - 15.0),
                        width,
                        &[(&url, FontId::proportional(11.5), p.text_dim)],
                    );
                    widgets::row_actions(ui, rect, ("remote", &r.name), |ui| {
                        let more = widgets::icon_button(ui, Icon::More, "Remote actions");
                        egui::Popup::menu(&more).show(|ui| menu(ui, r, &mut action));
                    });
                    response.context_menu(|ui| menu(ui, r, &mut action));
                }
            });

        match action {
            Some(Action::Edit(r)) => {
                self.dialog = Some(Dialog::Remote {
                    repo,
                    name: r.name.clone(),
                    url: r.fetch_url.clone(),
                    existing: Some(r),
                });
            }
            Some(Action::Remove(name)) => {
                self.dialog = Some(Dialog::confirm(repo, Op::RemoteRemove(name)));
            }
            Some(Action::PushTags(name)) => {
                self.dialog = Some(Dialog::confirm(repo, Op::PushTags(name)));
            }
            None => {}
        }
    }
}
