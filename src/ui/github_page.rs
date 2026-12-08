//! GitHub page: Pull Requests (with inline comments, reply, and merge),
//! GitHub Actions workflow runs, and Issues (with one-click branch creation).
use crate::ui::widgets::Pointer as _;
use crate::theme::{Radius, Space, TextSize};
use crate::app::App;
use crate::github::api::{
    GhIssue, GhMergeMethod, GhPullRequest, GhWorkflowRun,
};
use crate::github::{self, GitHubRepo};
use crate::theme::Palette;
use crate::ui::dialogs::Dialog;
use crate::ui::fonts::semibold;
use crate::ui::jobs::{Data, Op};
use crate::ui::nav::slot_content;
use crate::ui::widgets;
use egui::{Color32, FontId, RichText, Stroke, vec2};
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GitHubSection {
    #[default]
    PullRequests,
    Actions,
    Issues,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GhPrFilter {
    #[default]
    Open,
    Closed,
    All,
}

impl GhPrFilter {
    pub fn as_api(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Closed => "closed",
            Self::All => "all",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Open => "Open",
            Self::Closed => "Closed",
            Self::All => "All",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GhIssueFilter {
    #[default]
    Open,
    Closed,
    All,
}

impl GhIssueFilter {
    pub fn as_api(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Closed => "closed",
            Self::All => "all",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Open => "Open",
            Self::Closed => "Closed",
            Self::All => "All",
        }
    }
}

impl App {
    pub(crate) fn github_ui(&mut self, ui: &mut egui::Ui) {
        let p = Palette::of(ui);
        let Some(repo_path) = self.selected().cloned() else {
            return;
        };
        let Some((remote_name, gh)) = self.view.github_repo.clone() else {
            widgets::empty_state(
                ui,
                "No GitHub remote detected",
                "Add a github.com remote (or configure a GitHub Enterprise host in Settings).",
            );
            return;
        };

        let loading = self.view.github_overview.loading
            || self.view.github_pr_list.loading
            || self.view.github_workflow_runs.loading
            || self.view.github_issues.loading;

        let mut do_refresh = false;
        let mut open_url: Option<String> = None;
        let mut open_create_pr = false;
        let mut open_settings = false;

        widgets::page_header(
            ui,
            &format!("GitHub · {}", gh.display_slug()),
            loading,
            |ui| {
                if ui.button("Refresh").clicked() {
                    do_refresh = true;
                }
                if ui.button("+ New PR…").clicked() {
                    open_create_pr = true;
                }
                if widgets::external_button(ui, "Issues").clicked() {
                    open_url = Some(gh.issues_url());
                }
                if widgets::external_button(ui, "Actions").clicked() {
                    open_url = Some(gh.actions_url());
                }
                if widgets::external_button(ui, "Releases").clicked() {
                    open_url = Some(gh.releases_url());
                }
                if widgets::external_button(ui, "Repo").clicked() {
                    open_url = Some(gh.repo_url());
                }
            },
        );

        // Auth & section bar.
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            for (sec, label) in [
                (GitHubSection::PullRequests, "Pull Requests"),
                (GitHubSection::Actions, "Actions"),
                (GitHubSection::Issues, "Issues"),
            ] {
                let active = self.view.github_section == sec;
                let btn = egui::Button::new(
                    RichText::new(label)
                        .font(semibold(TextSize::SM))
                        .color(if active { p.text } else { p.text_dim }),
                )
                .fill(if active { p.selected } else { p.panel_bg });
                if ui.add(btn).clicked() && self.view.github_section != sec {
                    self.view.github_section = sec;
                    if sec == GitHubSection::Actions && self.view.github_workflow_runs.data.is_none() {
                        self.load_github_runs(&gh);
                    }
                    if sec == GitHubSection::Issues && self.view.github_issues.data.is_none() {
                        self.load_github_issues(
                            &gh,
                            self.view.github_issue_filter,
                            self.view.github_issue_assigned_only,
                        );
                    }
                }
            }

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if let Some(Ok(ov)) = &self.view.github_overview.data {
                    ui.label(
                        RichText::new(format!("Auth: {} ({remote_name})", ov.auth_source))
                            .font(FontId::proportional(TextSize::XS))
                            .color(p.text_dim),
                    );
                } else if matches!(&self.view.github_overview.data, Some(Err(_))) {
                    if ui
                        .small_button(RichText::new("Configure Token…").color(p.accent))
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

        match self.view.github_section {
            GitHubSection::PullRequests => {
                self.github_prs_ui(ui, &repo_path, &remote_name, &gh, &p, &mut open_url);
            }
            GitHubSection::Actions => {
                self.github_actions_ui(ui, &gh, &p, &mut open_url);
            }
            GitHubSection::Issues => {
                self.github_issues_ui(ui, &repo_path, &gh, &p, &mut open_url);
            }
        }

        if do_refresh {
            self.refresh_github();
            if self.view.github_section == GitHubSection::Actions {
                self.load_github_runs(&gh);
            } else if self.view.github_section == GitHubSection::Issues {
                self.load_github_issues(
                    &gh,
                    self.view.github_issue_filter,
                    self.view.github_issue_assigned_only,
                );
            }
            if self.view.github_pr_filter != GhPrFilter::Open {
                self.load_github_prs(&gh, self.view.github_pr_filter);
            }
        }
        if open_create_pr {
            self.open_create_github_pr_dialog(&repo_path, &gh);
        }
        if open_settings {
            self.open_settings();
        }
        if let Some(url) = open_url {
            self.open_github_url(&url);
        }
    }

    fn github_prs_ui(
        &mut self,
        ui: &mut egui::Ui,
        repo_path: &PathBuf,
        remote_name: &str,
        gh: &GitHubRepo,
        p: &Palette,
        open_url: &mut Option<String>,
    ) {
        let mut next_filter = None;
        ui.horizontal(|ui| {
            ui.label(RichText::new("Status:").font(FontId::proportional(TextSize::SM)).color(p.text_dim));
            for f in [GhPrFilter::Open, GhPrFilter::Closed, GhPrFilter::All] {
                let active = self.view.github_pr_filter == f;
                let btn = egui::Button::new(
                    RichText::new(f.label())
                        .font(FontId::proportional(TextSize::SM))
                        .color(if active { p.text } else { p.text_dim }),
                )
                .fill(if active { p.selected } else { p.panel_bg });
                if ui.add(btn).clicked() && !active {
                    next_filter = Some(f);
                }
            }
        });
        if let Some(f) = next_filter {
            self.view.github_pr_filter = f;
            self.view.github_pr_selected = None;
            self.load_github_prs(gh, f);
        }
        ui.add_space(Space::SM);

        let prs: Vec<GhPullRequest> = if self.view.github_pr_filter == GhPrFilter::Open {
            match self.view.github_overview.data.as_ref() {
                Some(Ok(ov)) => ov.open_prs.clone(),
                Some(Err(e)) => {
                    widgets::empty_state(ui, "Could not load GitHub data", e);
                    return;
                }
                None => {
                    ui.centered_and_justified(|ui| ui.spinner());
                    return;
                }
            }
        } else {
            let Some(list) = slot_content(ui, &self.view.github_pr_list) else {
                return;
            };
            list.clone()
        };

        if prs.is_empty() {
            widgets::empty_state(
                ui,
                "No Pull Requests",
                "There are no pull requests matching the current filter.",
            );
            return;
        }

        if self
            .view
            .github_pr_selected
            .is_none_or(|sel| !prs.iter().any(|pr| pr.number == sel))
        {
            let first = prs[0].number;
            self.view.github_pr_selected = Some(first);
            self.load_github_pr_comments(gh, first);
        }

        let selected_num = self.view.github_pr_selected;
        let mut select_pr: Option<u64> = None;
        let mut checkout_branch: Option<String> = None;
        let mut merge_pr: Option<(u64, GhMergeMethod)> = None;
        let mut post_comment: Option<(u64, String)> = None;

        let total_w = ui.available_width();
        let left_w = (total_w * 0.44).clamp(280.0, 480.0);

        ui.horizontal_top(|ui| {
            // Left column: PR list
            ui.allocate_ui_with_layout(
                vec2(left_w, ui.available_height()),
                egui::Layout::top_down(egui::Align::LEFT),
                |ui| {
                    egui::ScrollArea::vertical()
                        .id_salt("gh-pr-list")
                        .show(ui, |ui| {
                            for pr in &prs {
                                let is_sel = selected_num == Some(pr.number);
                                let bg = if is_sel { p.selected } else { p.panel_bg };
                                let resp = egui::Frame::new()
                                    .fill(bg)
                                    .corner_radius(Radius::MD)
                                    .stroke(Stroke::new(
                                        1.0,
                                        if is_sel { p.accent } else { p.border },
                                    ))
                                    .inner_margin(egui::Margin::symmetric(10, 8))
                                    .show(ui, |ui| {
                                        ui.set_width(left_w - 24.0);
                                        ui.horizontal(|ui| {
                                            ui.label(
                                                RichText::new(format!("#{}", pr.number))
                                                    .font(semibold(TextSize::SM))
                                                    .color(p.accent),
                                            );
                                            let (fg, bbg) = pr_badge_colors(pr, p);
                                            badge(ui, pr.status_badge(), fg, bbg);
                                            for lbl in pr.labels.iter().take(2) {
                                                let (lfg, lbg) = label_colors(&lbl.color, p);
                                                badge(ui, &lbl.name, lfg, lbg);
                                            }
                                        });
                                        ui.label(
                                            RichText::new(&pr.title)
                                                .font(semibold(TextSize::SM))
                                                .color(p.text),
                                        );
                                        ui.horizontal(|ui| {
                                            ui.label(
                                                RichText::new(format!(
                                                    "{} → {}  ·  @{}",
                                                    pr.head_ref, pr.base_ref, pr.author
                                                ))
                                                .font(FontId::proportional(TextSize::XS))
                                                .color(p.text_dim),
                                            );
                                        });
                                    })
                                    .response
                                    .interact(egui::Sense::click())
                                    .pointer();
                                if resp.clicked() && selected_num != Some(pr.number) {
                                    select_pr = Some(pr.number);
                                }
                                ui.add_space(Space::XS);
                            }
                        });
                },
            );

            ui.separator();

            // Right column: PR details + comments + reply + merge
            ui.vertical(|ui| {
                if let Some(pr) = prs.iter().find(|x| Some(x.number) == selected_num) {
                    egui::ScrollArea::vertical()
                        .id_salt("gh-pr-detail")
                        .show(ui, |ui| {
                            ui.horizontal_wrapped(|ui| {
                                ui.label(
                                    RichText::new(format!("#{} {}", pr.number, pr.title))
                                        .font(semibold(TextSize::LG))
                                        .color(p.text),
                                );
                            });
                            ui.add_space(Space::XS);
                            ui.horizontal_wrapped(|ui| {
                                let (fg, bbg) = pr_badge_colors(pr, p);
                                badge(ui, pr.status_badge(), fg, bbg);
                                ui.label(
                                    RichText::new(format!(
                                        "{} → {}  ·  opened by @{}",
                                        pr.head_ref, pr.base_ref, pr.author
                                    ))
                                    .font(FontId::proportional(TextSize::SM))
                                    .color(p.text_dim),
                                );
                            });
                            if !pr.labels.is_empty() || !pr.requested_reviewers.is_empty() {
                                ui.add_space(Space::XS);
                                ui.horizontal_wrapped(|ui| {
                                    for lbl in &pr.labels {
                                        let (lfg, lbg) = label_colors(&lbl.color, p);
                                        badge(ui, &lbl.name, lfg, lbg);
                                    }
                                    if !pr.requested_reviewers.is_empty() {
                                        ui.label(
                                            RichText::new(format!(
                                                "Reviewers: {}",
                                                pr.requested_reviewers
                                                    .iter()
                                                    .map(|r| format!("@{r}"))
                                                    .collect::<Vec<_>>()
                                                    .join(", ")
                                            ))
                                            .font(FontId::proportional(TextSize::SM))
                                            .color(p.text_dim),
                                        );
                                    }
                                });
                            }

                            ui.add_space(Space::SM);
                            ui.horizontal_wrapped(|ui| {
                                if widgets::external_button(ui, "Open on GitHub").clicked() {
                                    *open_url = Some(pr.html_url.clone());
                                }
                                if !pr.head_ref.is_empty()
                                    && ui.button(format!("Checkout {}", pr.head_ref)).clicked()
                                {
                                    checkout_branch = Some(pr.head_ref.clone());
                                }
                                if pr.state == "open" && !pr.merged {
                                    ui.separator();
                                    egui::ComboBox::from_id_salt("gh-merge-method")
                                        .selected_text(self.view.github_merge_method.label())
                                        .width(155.0)
                                        .show_ui(ui, |ui| {
                                            for m in [
                                                GhMergeMethod::Merge,
                                                GhMergeMethod::Squash,
                                                GhMergeMethod::Rebase,
                                            ] {
                                                ui.selectable_value(
                                                    &mut self.view.github_merge_method,
                                                    m,
                                                    m.label(),
                                                );
                                            }
                                        })
                                        .response
                                        .pointer();
                                    let merge_btn = egui::Button::new(
                                        RichText::new("Merge PR").color(Color32::WHITE),
                                    )
                                    .fill(p.success_fill);
                                    if ui
                                        .add_enabled(!pr.draft, merge_btn)
                                        .on_hover_text(if pr.draft {
                                            "Draft PRs cannot be merged"
                                        } else {
                                            "Merge this pull request on GitHub"
                                        })
                                        .clicked()
                                    {
                                        merge_pr = Some((pr.number, self.view.github_merge_method));
                                    }
                                }
                            });

                            if !pr.body.trim().is_empty() {
                                ui.add_space(Space::SM);
                                egui::Frame::new()
                                    .fill(p.panel_bg)
                                    .corner_radius(Radius::MD)
                                    .stroke(Stroke::new(1.0, p.border))
                                    .inner_margin(egui::Margin::same(10))
                                    .show(ui, |ui| {
                                        ui.set_width(ui.available_width());
                                        ui.label(
                                            RichText::new(pr.body.trim())
                                                .font(FontId::proportional(TextSize::SM))
                                                .color(p.text),
                                        );
                                    });
                            }

                            ui.add_space(Space::SM);
                            ui.label(
                                RichText::new("Comments & Review")
                                    .font(semibold(TextSize::SM))
                                    .color(p.text),
                            );
                            ui.add_space(Space::XS);

                            if self.view.github_pr_comments.loading {
                                ui.spinner();
                            } else if let Some(Ok(comments)) = &self.view.github_pr_comments.data {
                                if comments.is_empty() {
                                    ui.label(
                                        RichText::new("No comments yet.")
                                            .font(FontId::proportional(TextSize::SM))
                                            .color(p.text_dim),
                                    );
                                } else {
                                    for c in comments {
                                        egui::Frame::new()
                                            .fill(p.panel_bg)
                                            .corner_radius(Radius::MD)
                                            .stroke(Stroke::new(1.0, p.border))
                                            .inner_margin(egui::Margin::same(8))
                                            .show(ui, |ui| {
                                                ui.set_width(ui.available_width());
                                                ui.horizontal_wrapped(|ui| {
                                                    ui.label(
                                                        RichText::new(format!("@{}", c.author))
                                                            .font(semibold(TextSize::SM))
                                                            .color(p.accent),
                                                    );
                                                    if let Some(path) = &c.path {
                                                        let loc = match c.line {
                                                            Some(l) => format!("{path}:{l}"),
                                                            None => path.clone(),
                                                        };
                                                        badge(ui, &loc, p.text_dim, p.bg);
                                                    }
                                                });
                                                ui.add_space(2.0);
                                                ui.label(
                                                    RichText::new(c.body.trim())
                                                        .font(FontId::proportional(TextSize::SM))
                                                        .color(p.text),
                                                );
                                            });
                                        ui.add_space(Space::XS);
                                    }
                                }
                            } else if let Some(Err(e)) = &self.view.github_pr_comments.data {
                                ui.label(
                                    RichText::new(e)
                                        .font(FontId::proportional(TextSize::SM))
                                        .color(p.deleted),
                                );
                            }

                            // Comment composer
                            ui.add_space(Space::SM);
                            ui.add(
                                egui::TextEdit::multiline(&mut self.view.github_comment_draft)
                                    .hint_text("Write a comment on this PR…")
                                    .desired_rows(3)
                                    .desired_width(f32::INFINITY),
                            );
                            ui.add_space(Space::XS);
                            ui.horizontal(|ui| {
                                let can_post = !self.view.github_comment_draft.trim().is_empty();
                                if ui
                                    .add_enabled(can_post, egui::Button::new("Post comment"))
                                    .clicked()
                                {
                                    let body = self.view.github_comment_draft.trim().to_string();
                                    self.view.github_comment_draft.clear();
                                    post_comment = Some((pr.number, body));
                                }
                            });
                        });
                }
            });
        });

        if let Some(num) = select_pr {
            self.view.github_pr_selected = Some(num);
            self.load_github_pr_comments(gh, num);
        }
        if let Some(branch) = checkout_branch {
            let local_exists = self
                .view
                .branch_list
                .items()
                .is_some_and(|list| list.0.iter().any(|b| !b.is_remote && b.name == branch));
            let target = if local_exists {
                branch
            } else {
                format!("{remote_name}/{branch}")
            };
            self.run_op(repo_path.clone(), Op::Checkout(target));
        }
        if let Some((num, method)) = merge_pr {
            self.jobs.merge_github_pr(gh.clone(), num, method);
        }
        if let Some((num, body)) = post_comment {
            self.jobs.post_github_pr_comment(gh.clone(), num, body);
        }
    }

    fn github_actions_ui(
        &mut self,
        ui: &mut egui::Ui,
        _gh: &GitHubRepo,
        p: &Palette,
        open_url: &mut Option<String>,
    ) {
        let runs: Vec<GhWorkflowRun> = if let Some(list) = self.view.github_workflow_runs.items() {
            list.clone()
        } else if let Some(Ok(ov)) = &self.view.github_overview.data {
            ov.recent_runs.clone()
        } else if let Some(Err(e)) = &self.view.github_overview.data {
            widgets::empty_state(ui, "Could not load workflow runs", e);
            return;
        } else {
            ui.centered_and_justified(|ui| ui.spinner());
            return;
        };

        if runs.is_empty() {
            widgets::empty_state(
                ui,
                "No GitHub Actions runs",
                "No recent workflow runs were found for this repository.",
            );
            return;
        }

        egui::ScrollArea::vertical()
            .id_salt("gh-actions-list")
            .show(ui, |ui| {
                for r in &runs {
                    workflow_run_row(ui, r, p, open_url);
                    ui.add_space(Space::XS);
                }
            });
    }

    fn github_issues_ui(
        &mut self,
        ui: &mut egui::Ui,
        repo_path: &PathBuf,
        gh: &GitHubRepo,
        p: &Palette,
        open_url: &mut Option<String>,
    ) {
        let mut reload = false;
        ui.horizontal(|ui| {
            ui.label(RichText::new("State:").font(FontId::proportional(TextSize::SM)).color(p.text_dim));
            for f in [GhIssueFilter::Open, GhIssueFilter::Closed, GhIssueFilter::All] {
                let active = self.view.github_issue_filter == f;
                let btn = egui::Button::new(
                    RichText::new(f.label())
                        .font(FontId::proportional(TextSize::SM))
                        .color(if active { p.text } else { p.text_dim }),
                )
                .fill(if active { p.selected } else { p.panel_bg });
                if ui.add(btn).clicked() && !active {
                    self.view.github_issue_filter = f;
                    reload = true;
                }
            }
            ui.separator();
            if ui
                .checkbox(&mut self.view.github_issue_assigned_only, "Assigned to me").pointer()
                .changed()
            {
                reload = true;
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if widgets::external_button(ui, "New Issue").clicked() {
                    *open_url = Some(format!("{}/new", gh.issues_url()));
                }
            });
        });
        if reload {
            self.load_github_issues(
                gh,
                self.view.github_issue_filter,
                self.view.github_issue_assigned_only,
            );
        }
        ui.add_space(Space::SM);

        let Some(items) = slot_content(ui, &self.view.github_issues) else {
            return;
        };
        if items.is_empty() {
            widgets::empty_state(
                ui,
                "No Issues",
                "No issues match the current filter.",
            );
            return;
        }

        let mut create_branch_for: Option<GhIssue> = None;
        let items_cloned = items.clone();
        egui::ScrollArea::vertical()
            .id_salt("gh-issues-list")
            .show(ui, |ui| {
                for issue in &items_cloned {
                    egui::Frame::new()
                        .fill(p.panel_bg)
                        .corner_radius(Radius::MD)
                        .stroke(Stroke::new(1.0, p.border))
                        .inner_margin(egui::Margin::symmetric(10, 8))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new(format!("#{}", issue.number))
                                        .font(semibold(TextSize::SM))
                                        .color(p.accent),
                                );
                                let (fg, bbg) = if issue.state == "open" {
                                    (p.added, p.added.gamma_multiply(0.15))
                                } else {
                                    (p.text_dim, p.bg)
                                };
                                badge(ui, &issue.state, fg, bbg);
                                ui.label(
                                    RichText::new(&issue.title)
                                        .font(semibold(TextSize::SM))
                                        .color(p.text),
                                );
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if widgets::external_small(ui, "Open").clicked() {
                                            *open_url = Some(issue.html_url.clone());
                                        }
                                        if ui
                                            .small_button("Branch")
                                            .on_hover_text("Create a new branch linked to this issue")
                                            .clicked()
                                        {
                                            create_branch_for = Some(issue.clone());
                                        }
                                    },
                                );
                            });
                            if !issue.labels.is_empty() || !issue.assignees.is_empty() {
                                ui.add_space(Space::XS);
                                ui.horizontal_wrapped(|ui| {
                                    for lbl in &issue.labels {
                                        let (lfg, lbg) = label_colors(&lbl.color, p);
                                        badge(ui, &lbl.name, lfg, lbg);
                                    }
                                    if !issue.assignees.is_empty() {
                                        ui.label(
                                            RichText::new(format!(
                                                "Assignees: {}",
                                                issue
                                                    .assignees
                                                    .iter()
                                                    .map(|a| format!("@{a}"))
                                                    .collect::<Vec<_>>()
                                                    .join(", ")
                                            ))
                                            .font(FontId::proportional(TextSize::XS))
                                            .color(p.text_dim),
                                        );
                                    }
                                });
                            }
                        });
                    ui.add_space(Space::XS);
                }
            });

        if let Some(issue) = create_branch_for {
            let slug: String = issue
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
            let suggested = if slug.is_empty() {
                format!("issue-{}", issue.number)
            } else {
                format!("issue-{}-{slug}", issue.number)
            };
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

    pub(crate) fn refresh_github(&mut self) {
        let Some((_, gh)) = self.view.github_repo.clone() else {
            return;
        };
        let id = self.id();
        self.view.github_overview.start(id);
        self.jobs.load(id, move || {
            let auth = github::auth::resolve(&gh);
            let res = github::api::fetch_repo_overview(&gh, &auth);
            Data::GitHubOverview(res)
        });
    }

    pub(crate) fn load_github_prs(&mut self, gh: &GitHubRepo, filter: GhPrFilter) {
        let gh = gh.clone();
        let id = self.id();
        self.view.github_pr_list.start(id);
        self.jobs.load(id, move || {
            let auth = github::auth::resolve(&gh);
            let res = github::api::list_pull_requests(&gh, &auth, filter.as_api());
            Data::GitHubPrList(res)
        });
    }

    pub(crate) fn load_github_pr_comments(&mut self, gh: &GitHubRepo, pr_number: u64) {
        let gh = gh.clone();
        let id = self.id();
        self.view.github_pr_comments.start(id);
        self.jobs.load(id, move || {
            let auth = github::auth::resolve(&gh);
            let res = github::api::list_pr_comments(&gh, &auth, pr_number);
            Data::GitHubPrComments { pr_number, result: res }
        });
    }

    pub(crate) fn load_github_runs(&mut self, gh: &GitHubRepo) {
        let gh = gh.clone();
        let id = self.id();
        self.view.github_workflow_runs.start(id);
        self.jobs.load(id, move || {
            let auth = github::auth::resolve(&gh);
            let res = github::api::list_workflow_runs(&gh, &auth);
            Data::GitHubWorkflowRuns(res)
        });
    }

    pub(crate) fn load_github_issues(
        &mut self,
        gh: &GitHubRepo,
        filter: GhIssueFilter,
        assigned_only: bool,
    ) {
        let gh = gh.clone();
        let id = self.id();
        self.view.github_issues.start(id);
        self.jobs.load(id, move || {
            let auth = github::auth::resolve(&gh);
            let res = github::api::list_issues(&gh, &auth, filter.as_api(), assigned_only);
            Data::GitHubIssues(res)
        });
    }

    pub(crate) fn open_github_url(&mut self, url: &str) {
        if let Err(e) = github::open_in_browser(url) {
            self.toasts.push(crate::ui::toasts::ToastKind::Error, "Could not open browser", e);
        }
    }

    pub(crate) fn open_create_github_pr_dialog(&mut self, repo: &PathBuf, gh: &GitHubRepo) {
        let source = self
            .repos
            .get(repo)
            .and_then(|s| s.status.as_ref())
            .map(|st| st.branch.clone())
            .unwrap_or_default();
        let target = self
            .view
            .github_overview
            .items()
            .and_then(|ov| ov.default_branch.clone())
            .unwrap_or_else(|| "main".into());
        let title = source
            .rsplit('/')
            .next()
            .unwrap_or(&source)
            .replace(['-', '_'], " ");
        self.dialog = Some(Dialog::CreateGitHubPr {
            gh: gh.clone(),
            source,
            target,
            title,
            description: String::new(),
            is_draft: false,
        });
    }
}

fn workflow_run_row(
    ui: &mut egui::Ui,
    r: &GhWorkflowRun,
    p: &Palette,
    open_url: &mut Option<String>,
) {
    let dot_color = if r.is_passing() {
        p.added
    } else if r.is_failing() {
        p.deleted
    } else if r.is_in_progress() {
        p.modified
    } else {
        p.text_dim
    };
    egui::Frame::new()
        .fill(p.panel_bg)
        .corner_radius(Radius::MD)
        .stroke(Stroke::new(1.0, p.border))
        .inner_margin(egui::Margin::symmetric(10, 7))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let (rect, _) = ui.allocate_exact_size(vec2(10.0, 10.0), egui::Sense::hover());
                ui.painter().circle_filled(rect.center(), 4.5, dot_color);
                ui.label(
                    RichText::new(&r.name)
                        .font(semibold(TextSize::SM))
                        .color(p.text),
                );
                if r.run_number > 0 {
                    ui.label(
                        RichText::new(format!("#{}", r.run_number))
                            .font(FontId::monospace(TextSize::SM))
                            .color(p.text_dim),
                    );
                }
                badge(ui, r.status_label(), dot_color, dot_color.gamma_multiply(0.15));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if widgets::external_small(ui, "Open").clicked() {
                        *open_url = Some(r.html_url.clone());
                    }
                    if !r.head_sha.is_empty() {
                        let short = &r.head_sha[..r.head_sha.len().min(7)];
                        ui.label(
                            RichText::new(short)
                                .font(FontId::monospace(TextSize::XS))
                                .color(p.text_dim),
                        );
                    }
                    if !r.head_branch.is_empty() {
                        ui.label(
                            RichText::new(format!("{} ({})", r.head_branch, r.event))
                                .font(FontId::proportional(TextSize::SM))
                                .color(p.text_dim),
                        );
                    }
                });
            });
            if !r.display_title.is_empty() && r.display_title != r.name {
                ui.label(
                    RichText::new(&r.display_title)
                        .font(FontId::proportional(TextSize::SM))
                        .color(p.text_dim),
                );
            }
        });
}

fn pr_badge_colors(pr: &GhPullRequest, p: &Palette) -> (Color32, Color32) {
    if pr.merged {
        (Color32::from_rgb(163, 113, 247), Color32::from_rgb(163, 113, 247).gamma_multiply(0.18))
    } else if pr.state == "closed" {
        (p.deleted, p.deleted.gamma_multiply(0.15))
    } else if pr.draft {
        (p.text_dim, p.bg)
    } else {
        (p.added, p.added.gamma_multiply(0.15))
    }
}

fn label_colors(hex: &str, p: &Palette) -> (Color32, Color32) {
    let hex = hex.trim_start_matches('#');
    if hex.len() == 6
        && let (Ok(r), Ok(g), Ok(b)) = (
            u8::from_str_radix(&hex[0..2], 16),
            u8::from_str_radix(&hex[2..4], 16),
            u8::from_str_radix(&hex[4..6], 16),
        )
    {
        let c = Color32::from_rgb(r, g, b);
        return (c, c.gamma_multiply(0.18));
    }
    (p.text_dim, p.bg)
}

fn badge(ui: &mut egui::Ui, text: &str, fg: Color32, bg: Color32) {
    egui::Frame::new()
        .fill(bg)
        .corner_radius(Radius::SM)
        .inner_margin(egui::Margin::symmetric(5, 1))
        .show(ui, |ui| {
            ui.label(RichText::new(text).font(FontId::proportional(TextSize::XS)).color(fg));
        });
}
