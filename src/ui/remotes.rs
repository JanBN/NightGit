//! Remotes page.
use crate::theme::TextSize;
use crate::app::App;
use crate::azure::AzureRepo;
use crate::git::Remote;
use crate::github::GitHubRepo;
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
    OpenAzure(String),
    OpenGitHub(String),
}

fn menu(
    ui: &mut egui::Ui,
    r: &Remote,
    az_url: Option<String>,
    gh_url: Option<String>,
    out: &mut Option<Action>,
) {
    ui.set_min_width(190.0);
    let mut item = |ui: &mut egui::Ui, label: &str, action: Action| {
        if ui.button(label).clicked() {
            *out = Some(action);
            ui.close();
        }
    };
    if let Some(url) = az_url {
        item(ui, "Open in Azure DevOps", Action::OpenAzure(url));
        ui.separator();
    }
    if let Some(url) = gh_url {
        item(ui, "Open on GitHub", Action::OpenGitHub(url));
        ui.separator();
    }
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
            let no_remotes = self.view.remote_list.items().is_some_and(|l| l.is_empty());
            self.dialog = Some(Dialog::Remote {
                repo: repo.clone(),
                existing: None,
                name: if no_remotes { "origin".to_owned() } else { String::new() },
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
                    let az = AzureRepo::parse_with_custom_hosts(
                        &r.fetch_url,
                        &self.settings.azure_custom_hosts,
                    );
                    let az_url = az.as_ref().map(AzureRepo::repo_url);
                    let gh = GitHubRepo::parse_with_custom_hosts(
                        &r.fetch_url,
                        &self.settings.github_custom_hosts,
                    );
                    let gh_url = gh.as_ref().map(GitHubRepo::repo_url);
                    let galley = ui.painter().layout_job(widgets::elided(
                        width * 0.7,
                        &[(&r.name, semibold(TextSize::MD), p.text)],
                    ));
                    let name_w = galley.size().x;
                    ui.painter().galley(pos2(left, rect.top() + 17.0 - galley.size().y / 2.0), galley, p.text);
                    if let Some(az) = &az {
                        widgets::pill(
                            ui.painter(),
                            left + name_w + 8.0,
                            rect.top() + 17.0,
                            &format!("Azure DevOps · {}/{}", az.org, az.project),
                            p.accent,
                        );
                    } else if let Some(gh) = &gh {
                        widgets::pill(
                            ui.painter(),
                            left + name_w + 8.0,
                            rect.top() + 17.0,
                            &format!("GitHub · {}", gh.display_slug()),
                            p.accent,
                        );
                    }
                    let url = if r.push_url == r.fetch_url {
                        r.fetch_url.clone()
                    } else {
                        format!("fetch {}    push {}", r.fetch_url, r.push_url)
                    };
                    widgets::text_line(
                        ui.painter(),
                        pos2(left, rect.bottom() - 15.0),
                        width,
                        &[(&url, FontId::proportional(TextSize::SM), p.text_dim)],
                    );
                    widgets::row_actions(ui, rect, ("remote", &r.name), |ui| {
                        let more = widgets::icon_button(ui, Icon::More, "Remote actions");
                        egui::Popup::menu(&more).show(|ui| menu(ui, r, az_url.clone(), gh_url.clone(), &mut action));
                    });
                    response.context_menu(|ui| menu(ui, r, az_url.clone(), gh_url.clone(), &mut action));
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
            Some(Action::OpenAzure(url)) => {
                self.open_azure_url(&url);
            }
            Some(Action::OpenGitHub(url)) => {
                self.open_github_url(&url);
            }
            None => {}
        }
    }
}
