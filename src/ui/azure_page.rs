//! Azure DevOps page: Pull Requests (with inline thread inspection), Pipelines/Builds,
//! and My Work Items (with one-click branch creation).
use crate::theme::{Radius, Space, TextSize};
use crate::app::App;
use crate::azure::api::{BuildStatus, PrThread, PullRequest, WorkItem};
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

/// How long to wait before asking again for a comment count that failed to load.
const COMMENT_COUNT_RETRY: std::time::Duration = std::time::Duration::from_secs(60);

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
                if widgets::external_button(ui, "Boards").clicked() {
                    open_url = Some(az.boards_url());
                }
                if widgets::external_button(ui, "Pipelines").clicked() {
                    open_url = Some(az.pipelines_url());
                }
                if widgets::external_button(ui, "Repo").clicked() {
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
                        .font(semibold(TextSize::SM))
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
                            .font(FontId::proportional(TextSize::XS))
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
        ui.add_space(Space::SM);
        ui.separator();
        ui.add_space(Space::SM);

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
                .corner_radius(Radius::MD);
            let search_resp = ui.add(
                egui::TextEdit::singleline(&mut self.view.azure_pr_search)
                    .frame(search_frame)
                    .hint_text("Filter by #id, title, branch, or author…")
                    .desired_width(240.0)
                    .margin(egui::Margin::symmetric(8, 4)),
            );
            let mut search_changed = search_resp.changed();
            if !self.view.azure_pr_search.is_empty()
                && crate::ui::widgets::icon_button(ui, crate::ui::widgets::Icon::Close, "Clear filter").clicked()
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
        ui.add_space(Space::XS);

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
                    && self
                        .view
                        .azure_pr_comment_counts_failed
                        .get(id)
                        .is_none_or(|at| at.elapsed() >= COMMENT_COUNT_RETRY)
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

        let total_avail_h = ui.available_height();
        let splitter_h = 12.0;
        let min_list_h = 96.0_f32.min(total_avail_h * 0.4);
        let min_threads_h = 150.0_f32.min(total_avail_h * 0.45);
        let max_list_h = (total_avail_h - splitter_h - min_threads_h).max(min_list_h);
        let default_ratio = if prs.len() <= 2 { 0.30 } else { 0.44 };
        let list_height = if selected_id.is_some() {
            let ratio = self.view.azure_pr_split_ratio.unwrap_or(default_ratio);
            (total_avail_h * ratio).clamp(min_list_h, max_list_h)
        } else {
            total_avail_h
        };

        ui.allocate_ui_with_layout(
            vec2(ui.available_width(), list_height),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("az-pr-list")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        for pr in &prs {
                            let is_selected = selected_id == Some(pr.id);
                            let frame_fill = if is_selected { p.selected } else { p.panel_bg };
                            egui::Frame::new()
                                .fill(frame_fill)
                                .stroke(Stroke::new(1.0, p.border))
                                .corner_radius(Radius::MD)
                                .inner_margin(egui::Margin::same(10))
                                .show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        ui.label(
                                            RichText::new(format!("#{}", pr.id))
                                                .monospace()
                                                .font(semibold(TextSize::MD))
                                                .color(p.accent),
                                        );
                                        ui.label(RichText::new(&pr.title).font(semibold(TextSize::MD)).color(p.text));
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
                                                if pr_action_button(ui, "Open", false, p)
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
                                    ui.add_space(Space::XS);
                                    ui.horizontal(|ui| {
                                        ui.label(
                                            RichText::new(format!(
                                                "{}  →  {}   ·   {}   ·   {}",
                                                pr.source_branch, pr.target_branch, pr.created_by, pr.creation_date
                                            ))
                                            .font(FontId::proportional(TextSize::SM))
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
                            ui.add_space(Space::XS);
                        }
                    });
            },
        );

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

        // Resizable comment threads drawer.
        if let Some(pr_id) = self.view.azure_pr_selected {
            draw_horizontal_splitter(
                ui,
                splitter_h,
                list_height,
                min_list_h,
                max_list_h,
                total_avail_h,
                p,
                &mut self.view.azure_pr_split_ratio,
            );

            let mut close_comments = false;
            egui::Frame::new()
                .fill(p.panel_bg)
                .stroke(Stroke::new(1.0, p.border))
                .corner_radius(Radius::LG)
                .inner_margin(egui::Margin::same(12))
                .show(ui, |ui| {
                    ui.set_min_size(ui.available_size());
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(format!("PR #{pr_id}"))
                                .monospace()
                                .font(semibold(TextSize::MD))
                                .color(p.accent),
                        );
                        ui.label(
                            RichText::new("Discussion Threads")
                                .font(semibold(TextSize::MD))
                                .color(p.text),
                        );
                        if let Some(Ok(threads)) = &self.view.azure_pr_threads.data {
                            let total = threads.len();
                            let active_count = threads
                                .iter()
                                .filter(|t| matches!(t.status.as_str(), "active" | "pending"))
                                .count();
                            let summary = if active_count > 0 {
                                format!("{active_count} active · {total} total")
                            } else {
                                format!("{total} threads")
                            };
                            badge(
                                ui,
                                &summary,
                                if active_count > 0 { p.accent } else { p.text_dim },
                                p.bg,
                            );
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if pr_action_button(ui, "Close", false, p)
                                .on_hover_text("Close discussion threads")
                                .clicked()
                            {
                                close_comments = true;
                            }
                            if pr_action_button(ui, "Open in Azure DevOps", false, p).clicked() {
                                *open_url = Some(az.pull_request_url(pr_id));
                            }
                        });
                    });
                    if close_comments {
                        return;
                    }
                    ui.add_space(Space::SM);
                    if let Some(threads) = slot_content(ui, &self.view.azure_pr_threads) {
                        if threads.is_empty() {
                            ui.add_space(Space::MD);
                            ui.label(
                                RichText::new("No review comments on this pull request.")
                                    .color(p.text_dim),
                            );
                        } else {
                            egui::ScrollArea::vertical()
                                .id_salt(("az-pr-threads", pr_id))
                                .auto_shrink([false, false])
                                .show(ui, |ui| {
                                    for t in threads {
                                        draw_pr_thread_card(ui, t, p);
                                        ui.add_space(Space::SM);
                                    }
                                });
                        }
                    }
                });
            if close_comments {
                self.view.azure_pr_selected = None;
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
                    ui.add_space(Space::XS);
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
                        .corner_radius(Radius::MD)
                        .inner_margin(egui::Margin::same(10))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new(format!("#{}", wi.id))
                                        .monospace()
                                        .font(semibold(TextSize::MD))
                                        .color(p.accent),
                                );
                                badge(ui, &wi.work_item_type, p.text_dim, p.bg);
                                badge(ui, &wi.state, p.modified, p.bg);
                                ui.label(RichText::new(&wi.title).font(semibold(TextSize::MD)).color(p.text));
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if widgets::external_small(ui, "Open").clicked() {
                                            *open_url = Some(wi.url.clone());
                                        }
                                        if ui.small_button("Create branch…").clicked() {
                                            create_branch_for = Some(wi.clone());
                                        }
                                    },
                                );
                            });
                        });
                    ui.add_space(Space::XS);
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
                let batch: Vec<(u64, Option<usize>)> = std::thread::scope(|s| {
                    let handles: Vec<_> = chunk
                        .iter()
                        .map(|&pr_id| {
                            let az = &az;
                            let auth = &auth;
                            let handle = s.spawn(move || {
                                azure::api::list_pr_threads(az, auth, pr_id)
                                    .ok()
                                    .map(|threads| threads.iter().map(|t| t.comments.len()).sum())
                            });
                            (pr_id, handle)
                        })
                        .collect();
                    handles
                        .into_iter()
                        .map(|(pr_id, h)| (pr_id, h.join().ok().flatten()))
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
        .corner_radius(Radius::MD)
        .inner_margin(egui::Margin::same(10))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                let (dot_rect, _) = ui.allocate_exact_size(vec2(10.0, 10.0), egui::Sense::hover());
                ui.painter().circle_filled(dot_rect.center(), 4.5, state_color);
                ui.label(RichText::new(&b.definition_name).font(semibold(TextSize::MD)).color(p.text));
                ui.label(
                    RichText::new(format!("#{}", b.build_number))
                        .monospace()
                        .color(p.text_dim),
                );
                badge(ui, state_text, state_color, p.bg);
                if !b.source_branch.is_empty() {
                    ui.label(
                        RichText::new(format!("on {}", b.source_branch))
                            .font(FontId::proportional(TextSize::SM))
                            .color(p.text_dim),
                    );
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if widgets::external_small(ui, "Open").clicked() {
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
            semibold(TextSize::SM)
        } else {
            FontId::proportional(TextSize::SM)
        })
        .color(if active { p.accent } else { p.text });
    let btn = egui::Button::new(text)
        .fill(if active {
            p.accent.gamma_multiply(0.14)
        } else {
            p.bg
        })
        .stroke(Stroke::new(1.0, if active { p.accent } else { p.border }))
        .corner_radius(Radius::MD)
        .min_size(vec2(0.0, 22.0));
    ui.add(btn)
}

fn badge(ui: &mut egui::Ui, text: &str, fg: Color32, bg: Color32) {
    egui::Frame::new()
        .fill(bg)
        .stroke(Stroke::new(1.0, fg.linear_multiply(0.5)))
        .corner_radius(Radius::SM)
        .inner_margin(egui::Margin::symmetric(6, 2))
        .show(ui, |ui| {
            ui.label(RichText::new(text).font(FontId::proportional(TextSize::XS)).color(fg));
        });
}

#[allow(clippy::too_many_arguments)]
fn draw_horizontal_splitter(
    ui: &mut egui::Ui,
    height: f32,
    current_list_h: f32,
    min_list_h: f32,
    max_list_h: f32,
    total_avail_h: f32,
    p: &Palette,
    stored_ratio: &mut Option<f32>,
) {
    let (split_rect, split_resp) = ui.allocate_exact_size(
        vec2(ui.available_width(), height),
        egui::Sense::click_and_drag(),
    );
    let active = split_resp.hovered() || split_resp.dragged();
    if active {
        ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeVertical);
    }

    let line_stroke = if active {
        Stroke::new(2.0, p.accent)
    } else {
        Stroke::new(1.0, p.border)
    };
    ui.painter()
        .hline(split_rect.x_range(), split_rect.center().y, line_stroke);

    let pill_rect = egui::Rect::from_center_size(split_rect.center(), vec2(38.0, 4.0));
    let pill_color = if active {
        p.accent
    } else {
        p.text_dim.gamma_multiply(0.45)
    };
    ui.painter().rect_filled(pill_rect, 2.0, pill_color);

    if split_resp.double_clicked() {
        *stored_ratio = None;
    } else {
        let dy = split_resp.drag_delta().y;
        if dy != 0.0 && total_avail_h > 0.0 {
            let new_h = (current_list_h + dy).clamp(min_list_h, max_list_h);
            *stored_ratio = Some((new_h / total_avail_h).clamp(0.12, 0.85));
        }
    }
    split_resp.on_hover_text("Drag to resize · Double-click to reset");
}

fn draw_pr_thread_card(ui: &mut egui::Ui, t: &PrThread, p: &Palette) {
    let (status_label, status_fg, status_bg) = thread_status_style(&t.status, p);

    egui::Frame::new()
        .fill(p.bg)
        .stroke(Stroke::new(1.0, p.border))
        .corner_radius(Radius::LG)
        .inner_margin(egui::Margin::ZERO)
        .show(ui, |ui| {
            // Card header with subtle gray tint and non-clipping right-aligned status badge.
            egui::Frame::new()
                .fill(p.panel_bg)
                .corner_radius(egui::CornerRadius {
                    nw: 8,
                    ne: 8,
                    sw: 0,
                    se: 0,
                })
                .inner_margin(egui::Margin::symmetric(12, 8))
                .show(ui, |ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        badge(ui, &status_label, status_fg, status_bg);
                        ui.add_space(Space::SM);
                        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                            if let Some(fp) = &t.file_path {
                                let clean = fp.trim_start_matches('/');
                                let (dir, file) = clean
                                    .rsplit_once('/')
                                    .unwrap_or(("", clean));
                                let file_with_line = match t.line {
                                    Some(l) => format!("{file}:{l}"),
                                    None => file.to_string(),
                                };
                                let full_loc = match t.line {
                                    Some(l) => format!("{fp}:{l}"),
                                    None => fp.clone(),
                                };
                                ui.label(
                                    RichText::new(file_with_line)
                                        .font(semibold(TextSize::SM))
                                        .color(p.accent),
                                )
                                .on_hover_text(&full_loc);
                                if !dir.is_empty() {
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(dir)
                                                .monospace()
                                                .font(FontId::monospace(TextSize::XS))
                                                .color(p.text_dim),
                                        )
                                        .truncate(),
                                    )
                                    .on_hover_text(&full_loc);
                                }
                            } else {
                                ui.label(
                                    RichText::new("General PR comment")
                                        .font(semibold(TextSize::SM))
                                        .color(p.text_dim),
                                );
                            }
                        });
                    });
                });

            // Hairline divider between header and comment body.
            let div_rect = ui.available_rect_before_wrap();
            ui.painter().hline(
                div_rect.x_range(),
                ui.cursor().top(),
                Stroke::new(1.0, p.border),
            );

            // Comments list.
            egui::Frame::new()
                .inner_margin(egui::Margin::symmetric(12, 10))
                .show(ui, |ui| {
                    for (idx, c) in t.comments.iter().enumerate() {
                        if idx > 0 {
                            ui.add_space(Space::SM);
                            let r = ui.available_rect_before_wrap();
                            ui.painter().hline(
                                r.x_range(),
                                ui.cursor().top(),
                                Stroke::new(1.0, p.border.gamma_multiply(0.65)),
                            );
                            ui.add_space(Space::SM);
                        }
                        ui.horizontal(|ui| {
                            draw_author_avatar(ui, &c.author, p);
                            ui.add_space(2.0);
                            ui.label(
                                RichText::new(&c.author)
                                    .font(semibold(TextSize::SM))
                                    .color(p.text),
                            );
                            let date_str = format_comment_date(&c.published_date);
                            if !date_str.is_empty() {
                                ui.label(
                                    RichText::new(format!("·  {date_str}"))
                                        .font(FontId::proportional(TextSize::XS))
                                        .color(p.text_dim),
                                );
                            }
                        });
                        ui.add_space(Space::XS);
                        ui.horizontal(|ui| {
                            ui.add_space(Space::XL);
                            ui.add(
                                egui::Label::new(
                                    RichText::new(c.content.trim())
                                        .font(FontId::proportional(TextSize::SM))
                                        .color(p.text),
                                )
                                .wrap(),
                            );
                        });
                    }
                });
        });
}

fn thread_status_style(status: &str, p: &Palette) -> (String, Color32, Color32) {
    match status {
        "active" => (
            "Active".to_string(),
            p.accent,
            p.accent.gamma_multiply(0.12),
        ),
        "pending" => (
            "Pending".to_string(),
            p.modified,
            p.modified.gamma_multiply(0.14),
        ),
        "fixed" => (
            "Fixed".to_string(),
            p.added,
            p.added.gamma_multiply(0.12),
        ),
        "closed" => (
            "Closed".to_string(),
            p.added,
            p.added.gamma_multiply(0.12),
        ),
        "wontFix" => ("Won't Fix".to_string(), p.text_dim, p.hover),
        "byDesign" => ("By Design".to_string(), p.text_dim, p.hover),
        other => (other.to_string(), p.text_dim, p.hover),
    }
}

fn draw_author_avatar(ui: &mut egui::Ui, author: &str, p: &Palette) {
    let size = 20.0;
    let (rect, _) = ui.allocate_exact_size(vec2(size, size), egui::Sense::hover());
    let hash: usize = author
        .bytes()
        .fold(0usize, |acc, b| acc.wrapping_mul(31).wrapping_add(b as usize));
    let palette = [p.accent, p.added, p.modified, p.conflict];
    let base = palette[hash % palette.len()];
    ui.painter()
        .circle_filled(rect.center(), size * 0.5, base.gamma_multiply(0.18));
    ui.painter().circle_stroke(
        rect.center(),
        size * 0.5,
        Stroke::new(1.0, base.gamma_multiply(0.4)),
    );

    let initials: String = author
        .split_whitespace()
        .filter_map(|w| w.chars().next())
        .take(2)
        .collect::<String>()
        .to_uppercase();
    let label = if initials.is_empty() {
        "?".to_string()
    } else {
        initials
    };
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        label,
        semibold(TextSize::XS),
        base,
    );
}

fn format_comment_date(raw: &str) -> String {
    let s = raw.trim();
    if let (Some(date), Some(time)) = (s.get(..10), s.get(11..16))
        && s.as_bytes().get(10) == Some(&b'T')
    {
        format!("{date} {time}")
    } else if let Some(date) = s.get(..10) {
        date.to_string()
    } else {
        String::new()
    }
}
