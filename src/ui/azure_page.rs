//! Azure DevOps page: Pull Requests (with inline thread inspection), Pipelines/Builds,
//! and My Work Items (with one-click branch creation).
use crate::app::App;
use crate::azure::api::{BuildStatus, PullRequest, WorkItem};
use crate::azure::{self, AzureRepo};
use crate::theme::Palette;
use crate::ui::dialogs::Dialog;
use crate::ui::fonts::semibold;
use crate::ui::jobs::{Data, Op};
use crate::ui::nav::slot_content;
use crate::ui::widgets;
use egui::{Color32, FontId, RichText, Stroke, vec2};
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AzureSection {
    #[default]
    PullRequests,
    Pipelines,
    WorkItems,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PrStatusFilter {
    #[default]
    Active,
    Completed,
    All,
}

impl PrStatusFilter {
    pub fn as_api(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Completed => "completed",
            Self::All => "all",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Active => "Active",
            Self::Completed => "Completed",
            Self::All => "All",
        }
    }
}

impl App {
    pub(crate) fn azure_ui(&mut self, ui: &mut egui::Ui) {
        let p = Palette::of(ui);
        let Some(repo_path) = self.selected().cloned() else {
            return;
        };
        let Some((remote_name, az)) = self.view.azure_repo.clone() else {
            widgets::empty_state(
                ui,
                "No Azure DevOps remote detected",
                "Add a dev.azure.com or visualstudio.com remote (or configure a custom host in Settings).",
            );
            return;
        };

        let loading = self.view.azure_overview.loading
            || self.view.azure_pr_list.loading
            || self.view.azure_work_items.loading;

        let mut do_refresh = false;
        let mut open_url: Option<String> = None;
        let mut open_create_pr = false;
        let mut open_settings = false;

        widgets::page_header(
            ui,
            &format!("Azure DevOps · {}", az.display_slug()),
            loading,
            |ui| {
                if ui.button("Refresh").clicked() {
                    do_refresh = true;
                }
                if ui.button("+ New PR…").clicked() {
                    open_create_pr = true;
                }
                if ui.button("Boards ↗").clicked() {
                    open_url = Some(az.boards_url());
                }
                if ui.button("Pipelines ↗").clicked() {
                    open_url = Some(az.pipelines_url());
                }
                if ui.button("Repo ↗").clicked() {
                    open_url = Some(az.repo_url());
                }
            },
        );

        // Auth & section bar.
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            for (sec, label) in [
                (AzureSection::PullRequests, "Pull Requests"),
                (AzureSection::Pipelines, "Pipelines"),
                (AzureSection::WorkItems, "My Work Items"),
            ] {
                let active = self.view.azure_section == sec;
                let btn = egui::Button::new(
                    RichText::new(label)
                        .font(semibold(12.0))
                        .color(if active { p.text } else { p.text_dim }),
                )
                .fill(if active { p.selected } else { p.panel_bg });
                if ui.add(btn).clicked() && self.view.azure_section != sec {
                    self.view.azure_section = sec;
                    if sec == AzureSection::WorkItems && self.view.azure_work_items.data.is_none() {
                        self.load_azure_work_items(&az);
                    }
                }
            }

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if let Some(Ok(ov)) = &self.view.azure_overview.data {
                    ui.label(
                        RichText::new(format!("Auth: {} ({remote_name})", ov.auth_source))
                            .font(FontId::proportional(11.0))
                            .color(p.text_dim),
                    );
                } else if matches!(&self.view.azure_overview.data, Some(Err(_))) {
                    if ui
                        .small_button(RichText::new("Configure PAT…").color(p.accent))
                        .clicked()
                    {
                        open_settings = true;
                    }
                }
            });
        });
        ui.add_space(6.0);
        ui.separator();
        ui.add_space(6.0);

        match self.view.azure_section {
            AzureSection::PullRequests => {
                self.azure_prs_ui(ui, &repo_path, &remote_name, &az, &p, &mut open_url);
            }
            AzureSection::Pipelines => {
                self.azure_pipelines_ui(ui, &az, &p, &mut open_url);
            }
            AzureSection::WorkItems => {
                self.azure_work_items_ui(ui, &repo_path, &az, &p, &mut open_url);
            }
        }

        if do_refresh {
            self.refresh_azure();
            if self.view.azure_section == AzureSection::WorkItems {
                self.load_azure_work_items(&az);
            }
            if self.view.azure_pr_filter != PrStatusFilter::Active {
                self.load_azure_prs(&az, self.view.azure_pr_filter);
            }
        }
        if open_create_pr {
            self.open_create_pr_dialog(&repo_path, &az);
        }
        if open_settings {
            self.open_settings();
        }
        if let Some(url) = open_url {
            self.open_azure_url(&url);
        }
    }

    fn azure_prs_ui(
        &mut self,
        ui: &mut egui::Ui,
        repo_path: &PathBuf,
        remote_name: &str,
        az: &AzureRepo,
        p: &Palette,
        open_url: &mut Option<String>,
    ) {
        let mut filter_changed = None;
        ui.horizontal(|ui| {
            ui.label(RichText::new("Status:").color(p.text_dim));
            for f in [PrStatusFilter::Active, PrStatusFilter::Completed, PrStatusFilter::All] {
                if ui
                    .selectable_label(self.view.azure_pr_filter == f, f.label())
                    .clicked()
                    && self.view.azure_pr_filter != f
                {
                    filter_changed = Some(f);
                }
            }
            ui.separator();
            let filter_active = !self.view.azure_pr_search.trim().is_empty();
            let active_border = Color32::from_rgb(249, 115, 22);
            let search_frame = egui::Frame::new()
                .fill(if filter_active {
                    active_border.gamma_multiply(0.08)
                } else {
                    p.bg
                })
                .stroke(if filter_active {
                    Stroke::new(2.0, active_border)
                } else {
                    Stroke::new(1.0, p.border)
                })
                .corner_radius(6.0);
            let search_resp = ui.add(
                egui::TextEdit::singleline(&mut self.view.azure_pr_search)
                    .frame(search_frame)
                    .hint_text("Filter by #id, title, branch, or author…")
                    .desired_width(240.0)
                    .margin(egui::Margin::symmetric(8, 4)),
            );
            let mut search_changed = search_resp.changed();
            if !self.view.azure_pr_search.is_empty()
                && ui.small_button("×").on_hover_text("Clear filter").clicked()
            {
                self.view.azure_pr_search.clear();
                search_changed = true;
            }
            if search_changed {
                self.config.azure_pr_search = self.view.azure_pr_search.clone();
                self.save_config();
            }
        });
        if let Some(f) = filter_changed {
            self.view.azure_pr_filter = f;
            self.view.azure_pr_selected = None;
            if f == PrStatusFilter::Active {
                self.refresh_azure();
            } else {
                self.load_azure_prs(az, f);
            }
        }
        ui.add_space(4.0);

        let all_prs: Vec<PullRequest> = if self.view.azure_pr_filter == PrStatusFilter::Active {
            let Some(ov) = slot_content(ui, &self.view.azure_overview) else {
                return;
            };
            ov.pull_requests.clone()
        } else {
            let Some(list) = slot_content(ui, &self.view.azure_pr_list) else {
                return;
            };
            list.clone()
        };

        if all_prs.is_empty() {
            widgets::empty_state(
                ui,
                "No pull requests",
                "There are no pull requests matching the selected filter.",
            );
            return;
        }

        let query = self.view.azure_pr_search.trim().to_lowercase();
        let prs: Vec<&PullRequest> = if query.is_empty() {
            all_prs.iter().collect()
        } else {
            all_prs
                .iter()
                .filter(|pr| {
                    let id_str = pr.id.to_string();
                    let hash_id = format!("#{}", pr.id);
                    id_str.contains(&query)
                        || hash_id.contains(&query)
                        || pr.title.to_lowercase().contains(&query)
                        || pr.source_branch.to_lowercase().contains(&query)
                        || pr.target_branch.to_lowercase().contains(&query)
                        || pr.created_by.to_lowercase().contains(&query)
                })
                .collect()
        };

        if prs.is_empty() {
            widgets::empty_state(
                ui,
                "No matching pull requests",
                "Try a different #id, title, branch, or author filter.",
            );
            return;
        }

        let missing_counts: Vec<u64> = prs
            .iter()
            .map(|pr| pr.id)
            .filter(|id| {
                !self.view.azure_pr_comment_counts.contains_key(id)
                    && !self.view.azure_pr_comment_counts_pending.contains(id)
            })
            .take(25)
            .collect();
        if !missing_counts.is_empty() {
            self.view
                .azure_pr_comment_counts_pending
                .extend(missing_counts.iter().copied());
            self.load_azure_pr_comment_counts(az, missing_counts);
        }

        let mut select_pr: Option<u64> = None;
        let mut checkout_branch: Option<String> = None;
        let mut worktree_branch: Option<String> = None;
        let selected_id = self.view.azure_pr_selected;

        let list_height = if selected_id.is_some() {
            (ui.available_height() * 0.56).max(160.0)
        } else {
            ui.available_height()
        };

        egui::ScrollArea::vertical()
            .id_salt("az-pr-list")
            .max_height(list_height)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for pr in &prs {
                    let is_selected = selected_id == Some(pr.id);
                    let frame_fill = if is_selected { p.selected } else { p.panel_bg };
                    egui::Frame::new()
                        .fill(frame_fill)
                        .stroke(Stroke::new(1.0, p.border))
                        .corner_radius(6.0)
                        .inner_margin(egui::Margin::same(10))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new(format!("#{}", pr.id))
                                        .monospace()
                                        .font(semibold(13.0))
                                        .color(p.accent),
                                );
                                ui.label(RichText::new(&pr.title).font(semibold(13.5)).color(p.text));
                                if pr.is_draft {
                                    badge(ui, "DRAFT", p.text_dim, p.bg);
                                }
                                if pr.has_conflicts() {
                                    badge(ui, "CONFLICTS", p.deleted, p.bg);
                                }
                                let (approved, waiting, rejected) = pr.vote_summary();
                                if rejected > 0 {
                                    badge(ui, &format!("{rejected} Rejected"), p.deleted, p.bg);
                                } else if waiting > 0 {
                                    badge(ui, &format!("{waiting} Waiting"), p.modified, p.bg);
                                } else if approved > 0 {
                                    badge(ui, &format!("{approved} Approved"), p.added, p.bg);
                                }

                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if pr_action_button(ui, "Open ↗", false, p)
                                            .on_hover_text("Open pull request in Azure DevOps")
                                            .clicked()
                                        {
                                            *open_url = Some(pr.url.clone());
                                        }
                                        let comments_label = match self.view.azure_pr_comment_counts.get(&pr.id) {
                                            Some(n) => format!("Comments ({n})"),
                                            None => "Comments".to_string(),
                                        };
                                        if pr_action_button(ui, &comments_label, is_selected, p)
                                            .on_hover_text(if is_selected {
                                                "Hide discussion threads"
                                            } else {
                                                "Show discussion threads"
                                            })
                                            .clicked()
                                        {
                                            select_pr = Some(pr.id);
                                        }
                                    },
                                );
                            });
                            ui.add_space(4.0);
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new(format!(
                                        "{}  →  {}   ·   {}   ·   {}",
                                        pr.source_branch, pr.target_branch, pr.created_by, pr.creation_date
                                    ))
                                    .font(FontId::proportional(11.5))
                                    .color(p.text_dim),
                                );
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if pr_action_button(ui, "+ Worktree", false, p)
                                            .on_hover_text(format!(
                                                "Checkout {remote_name}/{} in a new worktree",
                                                pr.source_branch
                                            ))
                                            .clicked()
                                        {
                                            worktree_branch = Some(format!("{remote_name}/{}", pr.source_branch));
                                        }
                                        if pr_action_button(ui, "Checkout", false, p)
                                            .on_hover_text(format!(
                                                "Checkout {remote_name}/{}",
                                                pr.source_branch
                                            ))
                                            .clicked()
                                        {
                                            checkout_branch = Some(format!("{remote_name}/{}", pr.source_branch));
                                        }
                                    },
                                );
                            });
                        });
                    ui.add_space(4.0);
                }
            });

        if let Some(pr_id) = select_pr {
            if self.view.azure_pr_selected == Some(pr_id) {
                self.view.azure_pr_selected = None;
            } else {
                self.view.azure_pr_selected = Some(pr_id);
                self.load_azure_pr_threads(az, pr_id);
            }
        }
        if let Some(branch) = checkout_branch {
            self.run_op(repo_path.clone(), Op::Checkout(branch));
        }
        if let Some(branch) = worktree_branch {
            self.new_worktree_for(repo_path.clone(), Some(branch));
        }

        // Comment threads drawer.
        if let Some(pr_id) = self.view.azure_pr_selected {
            let mut close_comments = false;
            ui.add_space(6.0);
            ui.separator();
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(format!("PR #{pr_id} Discussion Threads"))
                        .font(semibold(13.0))
                        .color(p.text),
                );
                if ui.small_button("Open in Azure DevOps ↗").clicked() {
                    *open_url = Some(az.pull_request_url(pr_id));
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.small_button("×").on_hover_text("Close comments").clicked() {
                        close_comments = true;
                    }
                });
            });
            if close_comments {
                self.view.azure_pr_selected = None;
                return;
            }
            ui.add_space(4.0);
            if let Some(threads) = slot_content(ui, &self.view.azure_pr_threads) {
                if threads.is_empty() {
                    ui.label(RichText::new("No review comments on this pull request.").color(p.text_dim));
                } else {
                    egui::ScrollArea::vertical()
                        .id_salt(("az-pr-threads", pr_id))
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            for t in threads {
                                egui::Frame::new()
                                    .fill(p.panel_bg)
                                    .stroke(Stroke::new(1.0, p.border))
                                    .corner_radius(5.0)
                                    .inner_margin(egui::Margin::same(8))
                                    .show(ui, |ui| {
                                        ui.horizontal(|ui| {
                                            if let Some(fp) = &t.file_path {
                                                let loc = match t.line {
                                                    Some(l) => format!("{fp}:{l}"),
                                                    None => fp.clone(),
                                                };
                                                ui.label(RichText::new(loc).monospace().small().color(p.accent));
                                            } else {
                                                ui.label(RichText::new("General comment").small().color(p.text_dim));
                                            }
                                            badge(ui, &t.status, p.text_dim, p.bg);
                                        });
                                        for c in &t.comments {
                                            ui.add_space(3.0);
                                            ui.label(
                                                RichText::new(&c.author)
                                                    .font(semibold(11.5))
                                                    .color(p.text),
                                            );
                                            ui.label(RichText::new(&c.content).color(p.text));
                                        }
                                    });
                                ui.add_space(4.0);
                            }
                        });
                }
            }
        }
    }

    fn azure_pipelines_ui(
        &mut self,
        ui: &mut egui::Ui,
        _az: &AzureRepo,
        p: &Palette,
        open_url: &mut Option<String>,
    ) {
        let Some(ov) = slot_content(ui, &self.view.azure_overview) else {
            return;
        };
        if ov.builds.is_empty() {
            widgets::empty_state(
                ui,
                "No recent pipeline runs",
                "No Azure Pipelines builds were found for this repository.",
            );
            return;
        }
        egui::ScrollArea::vertical()
            .id_salt("az-builds-list")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for b in &ov.builds {
                    build_row(ui, b, p, open_url);
                    ui.add_space(4.0);
                }
            });
    }

    fn azure_work_items_ui(
        &mut self,
        ui: &mut egui::Ui,
        repo_path: &PathBuf,
        _az: &AzureRepo,
        p: &Palette,
        open_url: &mut Option<String>,
    ) {
        let Some(items) = slot_content(ui, &self.view.azure_work_items) else {
            return;
        };
        if items.is_empty() {
            widgets::empty_state(
                ui,
                "No active work items assigned to you",
                "Work items assigned to @Me in this project will appear here.",
            );
            return;
        }
        let mut create_branch_for: Option<WorkItem> = None;
        egui::ScrollArea::vertical()
            .id_salt("az-wi-list")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for wi in items {
                    egui::Frame::new()
                        .fill(p.panel_bg)
                        .stroke(Stroke::new(1.0, p.border))
                        .corner_radius(6.0)
                        .inner_margin(egui::Margin::same(10))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new(format!("#{}", wi.id))
                                        .monospace()
                                        .font(semibold(13.0))
                                        .color(p.accent),
                                );
                                badge(ui, &wi.work_item_type, p.text_dim, p.bg);
                                badge(ui, &wi.state, p.modified, p.bg);
                                ui.label(RichText::new(&wi.title).font(semibold(13.0)).color(p.text));
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if ui.small_button("Open ↗").clicked() {
                                            *open_url = Some(wi.url.clone());
                                        }
                                        if ui.small_button("Create branch…").clicked() {
                                            create_branch_for = Some(wi.clone());
                                        }
                                    },
                                );
                            });
                        });
                    ui.add_space(4.0);
                }
            });

        if let Some(wi) = create_branch_for {
            let slug: String = wi
                .title
                .to_lowercase()
                .chars()
                .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
                .collect::<String>()
                .split('-')
                .filter(|s| !s.is_empty())
                .take(5)
                .collect::<Vec<_>>()
                .join("-");
            let prefix = if wi.work_item_type.eq_ignore_ascii_case("bug") {
                "bugfix"
            } else {
                "feature"
            };
            let suggested = format!("{prefix}/{}-{slug}", wi.id);
            let start = self
                .repos
                .get(repo_path)
                .and_then(|s| s.status.as_ref())
                .map(|st| st.branch.clone())
                .filter(|b| !b.is_empty())
                .unwrap_or_else(|| "HEAD".into());
            self.dialog = Some(Dialog::NewBranch {
                repo: repo_path.clone(),
                start,
                name: suggested,
                switch: true,
            });
        }
    }

    pub(crate) fn refresh_azure(&mut self) {
        let Some(az) = self.view.azure_repo.as_ref().map(|(_, a)| a.clone()) else {
            return;
        };
        let id = self.id();
        self.view.azure_overview.start(id);
        self.jobs.load(id, move || {
            let auth = azure::auth::resolve(&az);
            Data::AzureOverview(azure::api::fetch_repo_overview(&az, &auth))
        });
    }

    pub(crate) fn load_azure_prs(&mut self, az: &AzureRepo, filter: PrStatusFilter) {
        let az = az.clone();
        let id = self.id();
        self.view.azure_pr_list.start(id);
        self.jobs.load(id, move || {
            let auth = azure::auth::resolve(&az);
            Data::AzurePrList(azure::api::list_pull_requests(&az, &auth, filter.as_api()))
        });
    }

    pub(crate) fn load_azure_pr_threads(&mut self, az: &AzureRepo, pr_id: u64) {
        let az = az.clone();
        let id = self.id();
        self.view.azure_pr_threads.start(id);
        self.jobs.load(id, move || {
            let auth = azure::auth::resolve(&az);
            Data::AzurePrThreads {
                pr_id,
                result: azure::api::list_pr_threads(&az, &auth, pr_id),
            }
        });
    }

    fn load_azure_pr_comment_counts(&mut self, az: &AzureRepo, pr_ids: Vec<u64>) {
        let az = az.clone();
        let id = self.id();
        self.jobs.load(id, move || {
            let auth = azure::auth::resolve(&az);
            let mut results = Vec::with_capacity(pr_ids.len());
            for chunk in pr_ids.chunks(6) {
                let batch: Vec<(u64, usize)> = std::thread::scope(|s| {
                    let handles: Vec<_> = chunk
                        .iter()
                        .map(|&pr_id| {
                            let az = &az;
                            let auth = &auth;
                            s.spawn(move || {
                                azure::api::list_pr_threads(az, auth, pr_id)
                                    .ok()
                                    .map(|threads| {
                                        let count: usize =
                                            threads.iter().map(|t| t.comments.len()).sum();
                                        (pr_id, count)
                                    })
                            })
                        })
                        .collect();
                    handles
                        .into_iter()
                        .filter_map(|h| h.join().ok().flatten())
                        .collect()
                });
                results.extend(batch);
            }
            Data::AzurePrCommentCounts(results)
        });
    }

    pub(crate) fn load_azure_work_items(&mut self, az: &AzureRepo) {
        let az = az.clone();
        let id = self.id();
        self.view.azure_work_items.start(id);
        self.jobs.load(id, move || {
            let auth = azure::auth::resolve(&az);
            Data::AzureWorkItems(azure::api::list_my_work_items(&az, &auth))
        });
    }

    pub(crate) fn open_azure_url(&mut self, url: &str) {
        if let Err(e) = azure::open_in_browser(url) {
            self.toasts.push(crate::ui::toasts::ToastKind::Error, "Could not open browser", e);
        }
    }

    pub(crate) fn open_create_pr_dialog(&mut self, repo: &PathBuf, az: &AzureRepo) {
        let source = self
            .repos
            .get(repo)
            .and_then(|s| s.status.as_ref())
            .map(|st| st.branch.clone())
            .unwrap_or_default();
        let target = self
            .view
            .azure_overview
            .items()
            .and_then(|o| o.default_branch.clone())
            .unwrap_or_else(|| "main".into());
        let title = source
            .rsplit('/')
            .next()
            .unwrap_or(&source)
            .replace(['-', '_'], " ");
        let ids = azure::extract_work_item_ids(&format!("{source} {title}"))
            .into_iter()
            .map(|id| id.to_string())
            .collect::<Vec<_>>()
            .join(", ");
        self.dialog = Some(Dialog::CreatePullRequest {
            az: az.clone(),
            source,
            target,
            title,
            description: String::new(),
            is_draft: false,
            work_items: ids,
        });
    }
}

fn build_row(
    ui: &mut egui::Ui,
    b: &BuildStatus,
    p: &Palette,
    open_url: &mut Option<String>,
) {
    let (state_text, state_color) = if b.is_success() {
        ("Succeeded", p.added)
    } else if b.is_failed() {
        ("Failed", p.deleted)
    } else if b.is_running() {
        ("Running", p.modified)
    } else {
        (b.result.as_deref().unwrap_or(b.status.as_str()), p.text_dim)
    };
    egui::Frame::new()
        .fill(p.panel_bg)
        .stroke(Stroke::new(1.0, p.border))
        .corner_radius(6.0)
        .inner_margin(egui::Margin::same(10))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                let (dot_rect, _) = ui.allocate_exact_size(vec2(10.0, 10.0), egui::Sense::hover());
                ui.painter().circle_filled(dot_rect.center(), 4.5, state_color);
                ui.label(RichText::new(&b.definition_name).font(semibold(13.0)).color(p.text));
                ui.label(
                    RichText::new(format!("#{}", b.build_number))
                        .monospace()
                        .color(p.text_dim),
                );
                badge(ui, state_text, state_color, p.bg);
                if !b.source_branch.is_empty() {
                    ui.label(
                        RichText::new(format!("on {}", b.source_branch))
                            .font(FontId::proportional(11.5))
                            .color(p.text_dim),
                    );
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.small_button("Open ↗").clicked() {
                        *open_url = Some(b.url.clone());
                    }
                });
            });
        });
}

fn pr_action_button(
    ui: &mut egui::Ui,
    label: &str,
    active: bool,
    p: &Palette,
) -> egui::Response {
    let text = RichText::new(label)
        .font(if active {
            semibold(11.5)
        } else {
            FontId::proportional(11.5)
        })
        .color(if active { p.accent } else { p.text });
    let btn = egui::Button::new(text)
        .fill(if active {
            p.accent.gamma_multiply(0.14)
        } else {
            p.bg
        })
        .stroke(Stroke::new(1.0, if active { p.accent } else { p.border }))
        .corner_radius(5.0)
        .min_size(vec2(0.0, 22.0));
    ui.add(btn)
}

fn badge(ui: &mut egui::Ui, text: &str, fg: Color32, bg: Color32) {
    egui::Frame::new()
        .fill(bg)
        .stroke(Stroke::new(1.0, fg.linear_multiply(0.5)))
        .corner_radius(4.0)
        .inner_margin(egui::Margin::symmetric(6, 2))
        .show(ui, |ui| {
            ui.label(RichText::new(text).font(FontId::proportional(10.5)).color(fg));
        });
}
