//! Branches page and the quick branch switcher.
use crate::ui::widgets::Pointer as _;
use crate::theme::{Space, TextSize};
use crate::app::App;
use crate::azure;
use crate::git::{BranchInfo, Remote};
use crate::theme::Palette;
use crate::ui::dialogs::{Cleanup, Dialog};
use crate::ui::fonts::semibold;
use crate::ui::jobs::Op;
use crate::ui::nav::{Page, slot_content};
use crate::ui::toasts::ToastKind;
use crate::ui::widgets::{self, Icon};
use egui::{FontId, Key, Modifiers, Rect, RichText, pos2, vec2};
use std::collections::HashSet;
use std::path::PathBuf;

const SWITCH_ROW: f32 = 28.0;

#[derive(Clone, Copy, Default, PartialEq)]
pub enum Scope {
    #[default]
    All,
    Local,
    Remote,
}

#[derive(Clone, Copy, Default, PartialEq)]
pub enum StatusFilter {
    #[default]
    All,
    Merged,
    Unmerged,
    Gone,
    Unpublished,
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum SwitcherMode {
    #[default]
    Checkout,
    Merge,
}

#[derive(Default)]
pub struct Switcher {
    query: String,
    cursor: usize,
    mode: SwitcherMode,
}

enum Action {
    Checkout(String),
    PullBranch(String),
    NewFrom(String),
    Rename(String),
    Delete(String),
    DeleteRemote(String),
    Publish(String, String),
    SetUpstream(String, Option<String>),
    Compare(String),
    Merge(String),
    Rebase(String),
    AddWorktree(String),
    OpenWorktree(PathBuf),
    ShowInGraph(String),
    ToggleFavorite(String),
    OpenOnAzure(String),
    OpenPrOnAzure(u64),
    CreatePr(String),
    OpenOnGitHub(String),
    OpenPrOnGitHub(u64),
    CreateGitHubPr(String),
}

/// A local branch that is safe to offer for cleanup.
fn cleanable(b: &BranchInfo) -> bool {
    !b.is_remote
        && !b.is_current
        && b.worktree.is_none()
        && (b.merged || b.gone)
        && !matches!(b.name.as_str(), "main" | "master" | "develop")
}

/// Whether a branch row can be checked for bulk actions.
fn selectable(b: &BranchInfo) -> bool {
    !b.is_current && (b.is_remote || b.worktree.is_none())
}

fn menu(
    ui: &mut egui::Ui,
    b: &BranchInfo,
    is_fav: bool,
    remotes: &[Remote],
    upstreams: &[&str],
    has_azure: bool,
    az_pr_id: Option<u64>,
    has_github: bool,
    gh_pr_id: Option<u64>,
    out: &mut Option<Action>,
) {
    ui.set_min_width(230.0);
    let name = || b.name.clone();
    let mut item = |ui: &mut egui::Ui, label: &str, enabled: bool, action: Action| {
        if ui.add_enabled(enabled, egui::Button::new(label)).clicked() {
            *out = Some(action);
            ui.close();
        }
    };
    let fav_label = if is_fav { "Remove from favorites" } else { "Add to favorites" };
    item(ui, fav_label, true, Action::ToggleFavorite(name()));
    ui.separator();
    let other = !b.is_current;
    match &b.worktree {
        Some(path) if other => {
            item(ui, "Open its worktree", true, Action::OpenWorktree(path.clone()))
        }
        _ => item(ui, "Checkout", other, Action::Checkout(name())),
    }
    let mut pull_ff_clicked = false;
    if !b.is_remote && other && b.worktree.is_none() && b.upstream.is_some() && !b.gone {
        let can_ff = b.ahead == 0;
        let mut resp = ui.add_enabled(can_ff, egui::Button::new("Pull (fast-forward)"));
        if !can_ff {
            resp = resp.on_disabled_hover_text(
                "Branch has local commits; checkout to merge or rebase",
            );
        }
        pull_ff_clicked = resp.clicked();
    }
    item(ui, "New branch from here…", true, Action::NewFrom(name()));
    item(ui, "Add worktree…", b.worktree.is_none(), Action::AddWorktree(name()));
    ui.separator();
    item(ui, "Merge into current branch…", other, Action::Merge(name()));
    item(ui, "Rebase current branch onto this…", other, Action::Rebase(name()));
    item(ui, "Compare with current branch", other, Action::Compare(name()));
    item(ui, "Show in history", true, Action::ShowInGraph(name()));
    ui.separator();
    if b.is_remote {
        item(ui, "Delete remote branch…", true, Action::DeleteRemote(name()));
    } else {
        if b.upstream.is_none() || b.gone {
            for r in remotes {
                let label = format!("Publish to {}", r.name);
                item(ui, &label, true, Action::Publish(name(), r.name.clone()));
            }
        }
        item(ui, "Rename…", true, Action::Rename(name()));
        item(ui, "Delete…", other, Action::Delete(name()));
        ui.menu_button("Set upstream", |ui| {
            egui::ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
                for &u in upstreams {
                    if ui.selectable_label(b.upstream.as_deref() == Some(u), u).clicked() {
                        *out = Some(Action::SetUpstream(b.name.clone(), Some(u.to_owned())));
                        ui.close();
                    }
                }
                if upstreams.is_empty() {
                    ui.weak("No remote branches");
                }
            });
        });
        if b.upstream.is_some() && ui.button("Unset upstream").clicked() {
            *out = Some(Action::SetUpstream(b.name.clone(), None));
            ui.close();
        }
    }
    if pull_ff_clicked {
        *out = Some(Action::PullBranch(name()));
        ui.close();
    }
    ui.separator();
    if has_azure {
        if widgets::external_button(ui, "Open branch in Azure DevOps").clicked() {
            *out = Some(Action::OpenOnAzure(name()));
            ui.close();
        }
        if let Some(id) = az_pr_id {
            if widgets::external_button(ui, format!("Open PR #{id} in Azure DevOps")).clicked() {
                *out = Some(Action::OpenPrOnAzure(id));
                ui.close();
            }
        } else if ui.button("Create Pull Request…").clicked() {
            *out = Some(Action::CreatePr(name()));
            ui.close();
        }
        ui.separator();
    }
    if has_github {
        if widgets::external_button(ui, "Open branch on GitHub").clicked() {
            *out = Some(Action::OpenOnGitHub(name()));
            ui.close();
        }
        if let Some(id) = gh_pr_id {
            if widgets::external_button(ui, format!("Open PR #{id} on GitHub")).clicked() {
                *out = Some(Action::OpenPrOnGitHub(id));
                ui.close();
            }
        } else if ui.button("Create GitHub Pull Request…").clicked() {
            *out = Some(Action::CreateGitHubPr(name()));
            ui.close();
        }
        ui.separator();
    }
    if ui.button("Copy name").clicked() {
        ui.ctx().copy_text(b.name.clone());
        ui.close();
    }
}

fn paint_row(
    ui: &egui::Ui,
    rect: Rect,
    b: &BranchInfo,
    right_reserved: f32,
    pr_badge: Option<(u64, bool, bool)>,
    build_ok: Option<bool>,
) {
    let p = Palette::of(ui);
    let painter = ui.painter();
    let (top, bottom) = (rect.top() + 15.0, rect.bottom() - 14.0);
    let left = rect.left() + 50.0;
    let right = rect.right() - right_reserved;

    let dot = pos2(rect.left() + 37.0, top);
    if b.is_current {
        painter.circle_filled(dot, 4.5, p.accent);
    } else {
        painter.circle_stroke(dot, 3.5, egui::Stroke::new(1.2, p.text_dim));
    }

    // Name followed by badges.
    let color = if b.is_remote { p.text_dim } else { p.text };
    let galley = painter.layout_job(widgets::elided(
        (right - left) * 0.62,
        &[(&b.name, semibold(TextSize::MD), color)],
    ));
    let mut x = left + galley.size().x + 8.0;
    painter.galley(pos2(left, top - galley.size().y / 2.0), galley, color);
    if b.is_current {
        x += widgets::pill(painter, x, top, "current", p.accent);
    }
    if b.gone {
        x += widgets::pill(painter, x, top, "gone", p.deleted);
    }
    if b.merged && !b.is_current && !b.is_remote {
        x += widgets::pill(painter, x, top, "merged", p.added);
    }
    if b.worktree.is_some() && !b.is_current {
        x += widgets::pill(painter, x, top, "worktree", p.conflict);
    }
    if let Some((pr_id, is_draft, has_conflicts)) = pr_badge {
        let label = if is_draft {
            format!("PR #{pr_id} (draft)")
        } else if has_conflicts {
            format!("PR #{pr_id} !")
        } else {
            format!("PR #{pr_id}")
        };
        let color = if has_conflicts {
            p.deleted
        } else if is_draft {
            p.text_dim
        } else {
            p.accent
        };
        x += widgets::pill(painter, x, top, &label, color);
    }
    if let Some(ok) = build_ok {
        let color = if ok { p.added } else { p.deleted };
        painter.circle_filled(pos2(x + 4.0, top), 4.0, color);
    }

    // Sync state against the upstream.
    let mut sync = String::new();
    if b.ahead > 0 {
        sync.push_str(&format!("↑{} ", b.ahead));
    }
    if b.behind > 0 {
        sync.push_str(&format!("↓{} ", b.behind));
    }
    let upstream = match &b.upstream {
        Some(u) => u.as_str(),
        None if b.is_remote => "",
        None => "not published",
    };
    let mut edge = right;
    if !sync.is_empty() {
        let drawn = painter.text(
            pos2(edge, top),
            egui::Align2::RIGHT_CENTER,
            sync.trim_end(),
            semibold(TextSize::SM),
            p.accent,
        );
        edge = drawn.left() - 8.0;
    }
    if !upstream.is_empty() && edge - x > 60.0 {
        let galley = painter.layout_job(widgets::elided(
            edge - x - 8.0,
            &[(upstream, FontId::proportional(TextSize::SM), p.text_dim)],
        ));
        let pos = pos2(edge - galley.size().x, top - galley.size().y / 2.0);
        painter.galley(pos, galley, p.text_dim);
    }

    let hash = b.hash.get(..8).unwrap_or(&b.hash);
    let meta = format!("{}  ·  {}", b.author, b.date);
    let small = FontId::proportional(TextSize::SM);
    let meta_drawn = painter.text(
        pos2(right, bottom),
        egui::Align2::RIGHT_CENTER,
        &meta,
        small.clone(),
        p.text_dim,
    );
    widgets::text_line(
        painter,
        pos2(left, bottom),
        meta_drawn.left() - left - 12.0,
        &[
            (hash, FontId::monospace(TextSize::XS), p.text_dim),
            ("  ", small.clone(), p.text_dim),
            (&b.subject, small, p.text_dim),
        ],
    );
}

impl App {
    pub(crate) fn branches_ui(&mut self, ui: &mut egui::Ui) {
        let Some(repo) = self.selected().cloned() else {
            return;
        };
        let mut new_branch = false;
        let mut cleanup = false;
        let loading = self.view.branch_list.loading;
        widgets::page_header(ui, "Branches", loading, |ui| {
            new_branch = ui.button("New branch…").clicked();
            cleanup = ui
                .button("Clean up…")
                .on_hover_text("Delete branches that are merged or whose remote is gone")
                .clicked();
        });
        ui.horizontal_wrapped(|ui| {
            let filter_resp = ui.add(
                egui::TextEdit::singleline(&mut self.branch_filter)
                    .hint_text("Filter by name, author or subject")
                    .desired_width(260.0)
                    .margin(egui::Margin::symmetric(8, 5)),
            );
            widgets::active_filter_border(ui, &filter_resp, !self.branch_filter.trim().is_empty());
            for (scope, label) in
                [(Scope::All, "All"), (Scope::Local, "Local"), (Scope::Remote, "Remote")]
            {
                ui.selectable_value(&mut self.branch_scope, scope, label);
            }
            ui.separator();
            for (status, label) in [
                (StatusFilter::All, "All"),
                (StatusFilter::Merged, "Merged"),
                (StatusFilter::Unmerged, "Unmerged"),
                (StatusFilter::Gone, "Gone"),
                (StatusFilter::Unpublished, "Not published"),
            ] {
                ui.selectable_value(&mut self.branch_status, status, label);
            }
        });
        ui.add_space(Space::XS);

        let mut action = None;
        let Some((list, remotes)) = slot_content(ui, &self.view.branch_list) else {
            return;
        };
        self.branch_selected
            .retain(|k| list.iter().any(|b| b.name == k.0 && b.is_remote == k.1));

        let needle = self.branch_filter.trim().to_lowercase();
        let scope = self.branch_scope;
        let status = self.branch_status;
        let mut rows: Vec<&BranchInfo> = list
            .iter()
            .filter(|b| match scope {
                Scope::All => true,
                Scope::Local => !b.is_remote,
                Scope::Remote => b.is_remote,
            })
            .filter(|b| match status {
                StatusFilter::All => true,
                StatusFilter::Merged => b.merged && !b.is_current,
                StatusFilter::Unmerged => !b.merged,
                StatusFilter::Gone => b.gone,
                StatusFilter::Unpublished => !b.is_remote && b.upstream.is_none(),
            })
            .filter(|b| {
                needle.is_empty()
                    || [&b.name, &b.author, &b.subject]
                        .iter()
                        .any(|s| s.to_lowercase().contains(&needle))
            })
            .collect();
        rows.sort_by_key(|b| !self.settings.is_favorite_branch(&repo, &b.name));

        let selectable_keys: Vec<(String, bool)> =
            rows.iter().filter(|b| selectable(b)).map(|b| (b.name.clone(), b.is_remote)).collect();
        let mut all_visible = !selectable_keys.is_empty()
            && selectable_keys.iter().all(|k| self.branch_selected.contains(k));
        let mut bulk_dialog = None;
        let mut copy_names = false;

        ui.horizontal_wrapped(|ui| {
            let cb_label = format!("Select all ({})", selectable_keys.len());
            if ui
                .add_enabled(
                    !selectable_keys.is_empty(),
                    egui::Checkbox::new(&mut all_visible, cb_label),
                ).pointer()
                .changed()
            {
                if all_visible {
                    self.branch_selected.extend(selectable_keys.iter().cloned());
                } else {
                    for k in &selectable_keys {
                        self.branch_selected.remove(k);
                    }
                }
            }
            if !self.branch_selected.is_empty() {
                ui.separator();
                ui.label(RichText::new(format!("{} selected", self.branch_selected.len())).strong());
                if ui.button("Clear").clicked() {
                    self.branch_selected.clear();
                }

                let mut local_targets: Vec<(String, bool)> = Vec::new();
                let mut remote_targets: Vec<String> = Vec::new();
                let mut seen_remote: HashSet<String> = HashSet::new();
                for b in list.iter() {
                    if !self.branch_selected.contains(&(b.name.clone(), b.is_remote)) {
                        continue;
                    }
                    if b.is_remote {
                        if seen_remote.insert(b.name.clone()) {
                            remote_targets.push(b.name.clone());
                        }
                    } else {
                        if !b.is_current && b.worktree.is_none() {
                            local_targets.push((b.name.clone(), b.merged));
                        }
                        if let Some(up) = &b.upstream
                            && !b.gone
                            && seen_remote.insert(up.clone())
                        {
                            remote_targets.push(up.clone());
                        }
                    }
                }

                if !local_targets.is_empty()
                    && ui.button(format!("Delete local ({})…", local_targets.len())).clicked()
                {
                    bulk_dialog = Some(Dialog::BulkDeleteBranches {
                        repo: repo.clone(),
                        local: local_targets.clone(),
                        remote: Vec::new(),
                        force: false,
                    });
                }
                if !remote_targets.is_empty()
                    && ui.button(format!("Delete remote ({})…", remote_targets.len())).clicked()
                {
                    bulk_dialog = Some(Dialog::BulkDeleteBranches {
                        repo: repo.clone(),
                        local: Vec::new(),
                        remote: remote_targets.clone(),
                        force: false,
                    });
                }
                if !local_targets.is_empty()
                    && !remote_targets.is_empty()
                    && ui.button("Delete local & remote…").clicked()
                {
                    bulk_dialog = Some(Dialog::BulkDeleteBranches {
                        repo: repo.clone(),
                        local: local_targets,
                        remote: remote_targets,
                        force: false,
                    });
                }
                if ui.button("Copy names").clicked() {
                    copy_names = true;
                }
            }
        });
        ui.add_space(Space::XS);

        if rows.is_empty() {
            widgets::empty_state(ui, "No branches", "Nothing to show here.");
        }
        let upstreams: Vec<&str> =
            list.iter().filter(|b| b.is_remote).map(|b| b.name.as_str()).collect();

        let row_h = match crate::theme::density_of(ui.ctx()) {
            crate::settings_db::Density::Comfort => 46.0,
            crate::settings_db::Density::Compact => 38.0,
            crate::settings_db::Density::CompactCompact => 32.0,
        };
        ui.spacing_mut().item_spacing.y = 0.0;
        egui::ScrollArea::vertical()
            .id_salt("branch-list")
            .auto_shrink([false, false])
            .show_rows(ui, row_h, rows.len(), |ui, range| {
                for &b in &rows[range] {
                    let key = (b.name.clone(), b.is_remote);
                    let is_checked = self.branch_selected.contains(&key);
                    let (rect, response) = widgets::list_row(ui, row_h, is_checked);
                    let response = if !b.is_current { response.pointer() } else { response };
                    let has_azure = self.view.azure_repo.is_some();
                    let has_github = self.view.github_repo.is_some();
                    let remote_names: Vec<&str> = remotes.iter().map(|r| r.name.as_str()).collect();
                    let bare_branch = if b.is_remote {
                        azure::strip_remote_prefix(&b.name, &remote_names)
                    } else {
                        b.name.as_str()
                    };
                    let ov = self.view.azure_overview.items();
                    let matching_pr = ov.and_then(|o| {
                        o.pull_requests
                            .iter()
                            .find(|pr| pr.source_branch == bare_branch)
                    });
                    let gh_ov = self.view.github_overview.items();
                    let matching_gh_pr = gh_ov.and_then(|o| {
                        o.open_prs
                            .iter()
                            .find(|pr| pr.head_ref == bare_branch)
                    });
                    let pr_badge = matching_pr
                        .map(|pr| (pr.id, pr.is_draft, pr.has_conflicts()))
                        .or_else(|| matching_gh_pr.map(|pr| (pr.number, pr.draft, false)));
                    let build_ok = ov
                        .and_then(|o| {
                            o.builds
                                .iter()
                                .find(|bld| bld.source_branch == bare_branch && bld.result.is_some())
                                .map(|bld| bld.is_success())
                        })
                        .or_else(|| {
                            gh_ov.and_then(|o| {
                                o.recent_runs
                                    .iter()
                                    .find(|run| run.head_branch == bare_branch && !run.is_in_progress())
                                    .map(|run| run.is_passing())
                            })
                        });
                    let az_pr_id = matching_pr.map(|pr| pr.id);
                    let gh_pr_id = matching_gh_pr.map(|pr| pr.number);
                    let can_publish =
                        !b.is_remote && (b.upstream.is_none() || b.gone) && !remotes.is_empty();
                    let can_pull_ff = !b.is_remote
                        && !b.is_current
                        && b.worktree.is_none()
                        && b.upstream.is_some()
                        && !b.gone
                        && b.ahead == 0
                        && b.behind > 0;
                    let right_reserved = if can_publish || can_pull_ff { 68.0 } else { 44.0 };
                    paint_row(ui, rect, b, right_reserved, pr_badge, build_ok);

                    let cb_rect = Rect::from_min_size(
                        pos2(rect.left() + 8.0, rect.center().y - 10.0),
                        vec2(20.0, 20.0),
                    );
                    let mut cb_ui = ui.new_child(
                        egui::UiBuilder::new()
                            .id_salt(("branch-cb", &b.name, b.is_remote))
                            .max_rect(cb_rect)
                            .layout(egui::Layout::left_to_right(egui::Align::Center)),
                    );
                    let mut checked = is_checked;
                    let can_select = selectable(b);
                    let mut cb = cb_ui
                        .add_enabled(can_select, egui::Checkbox::without_text(&mut checked)).pointer();
                    if !can_select {
                        let reason = if b.is_current {
                            "Current branch"
                        } else {
                            "Checked out in a worktree"
                        };
                        cb = cb.on_disabled_hover_text(reason);
                    }
                    if cb.changed() {
                        if checked {
                            self.branch_selected.insert(key);
                        } else {
                            self.branch_selected.remove(&key);
                        }
                    }

                    let is_fav = self.settings.is_favorite_branch(&repo, &b.name);
                    let id = ("branch", &b.name, b.is_remote);
                    let row_hovered = ui.rect_contains_pointer(rect);
                    widgets::row_actions(ui, rect, id, |ui| {
                        let more = widgets::icon_button(ui, Icon::More, "Branch actions");
                        egui::Popup::menu(&more)
                            .show(|ui| menu(ui, b, is_fav, remotes, &upstreams, has_azure, az_pr_id, has_github, gh_pr_id, &mut action));
                        if can_pull_ff {
                            let tip = format!(
                                "Pull (fast-forward to {}, {} behind)",
                                b.upstream.as_deref().unwrap_or("upstream"),
                                b.behind
                            );
                            if widgets::icon_button(ui, Icon::Pull, &tip).clicked() {
                                action = Some(Action::PullBranch(b.name.clone()));
                            }
                        }
                        if can_publish {
                            if remotes.len() == 1 {
                                let tip = format!("Publish to {}", remotes[0].name);
                                if widgets::icon_button(ui, Icon::Publish, &tip).clicked() {
                                    action = Some(Action::Publish(
                                        b.name.clone(),
                                        remotes[0].name.clone(),
                                    ));
                                }
                            } else {
                                let pub_btn = widgets::icon_button(
                                    ui,
                                    Icon::Publish,
                                    "Publish branch to remote…",
                                );
                                egui::Popup::menu(&pub_btn).show(|ui| {
                                    for r in remotes {
                                        if ui.button(format!("Publish to {}", r.name)).clicked() {
                                            action = Some(Action::Publish(
                                                b.name.clone(),
                                                r.name.clone(),
                                            ));
                                            ui.close();
                                        }
                                    }
                                });
                            }
                        }
                        if is_fav || row_hovered {
                            let p = Palette::of(ui);
                            let star = if is_fav { "★" } else { "☆" };
                            let color = if is_fav { p.modified } else { p.text_dim };
                            let tip = if is_fav {
                                "Remove from favorites"
                            } else {
                                "Add to favorites"
                            };
                            if ui
                                .add(
                                    egui::Button::new(RichText::new(star).color(color))
                                        .frame(false)
                                        .min_size(vec2(20.0, 20.0)),
                                )
                                .on_hover_text(tip)
                                .clicked()
                            {
                                action = Some(Action::ToggleFavorite(b.name.clone()));
                            }
                        }
                    });
                    if response.double_clicked() && !b.is_current {
                        action = Some(match &b.worktree {
                            Some(path) => Action::OpenWorktree(path.clone()),
                            None => Action::Checkout(b.name.clone()),
                        });
                    }
                    response.context_menu(|ui| menu(ui, b, is_fav, remotes, &upstreams, has_azure, az_pr_id, has_github, gh_pr_id, &mut action));
                }
            });

        if copy_names {
            let names: Vec<&str> = list
                .iter()
                .filter(|b| self.branch_selected.contains(&(b.name.clone(), b.is_remote)))
                .map(|b| b.name.as_str())
                .collect();
            let count = names.len();
            ui.ctx().copy_text(names.join("\n"));
            self.toasts.push(
                ToastKind::Info,
                "Copied branch names",
                format!("{count} branch name(s) copied to clipboard."),
            );
        }
        if let Some(d) = bulk_dialog {
            self.dialog = Some(d);
        }

        if cleanup {
            let items: Vec<Cleanup> = list
                .iter()
                .filter(|b| cleanable(b))
                .map(|b| Cleanup {
                    name: b.name.clone(),
                    merged: b.merged,
                    gone: b.gone,
                    // Unmerged ones lose commits: the user has to opt in.
                    checked: b.merged,
                })
                .collect();
            if items.is_empty() {
                self.toasts.push(
                    ToastKind::Info,
                    "Nothing to clean up",
                    "No merged or gone branches (main, master and develop are never listed).",
                );
            } else {
                self.dialog = Some(Dialog::Cleanup { repo: repo.clone(), items });
            }
        }
        if new_branch {
            action = Some(Action::NewFrom("HEAD".into()));
        }
        if let Some(action) = action {
            self.branch_action(repo, action);
        }
    }

    fn branch_action(&mut self, repo: PathBuf, action: Action) {
        match action {
            Action::Checkout(name) => self.request_checkout(name),
            Action::PullBranch(branch) => self.run_op(repo, Op::PullBranch { branch }),
            Action::NewFrom(start) => {
                self.dialog = Some(Dialog::NewBranch {
                    repo,
                    start,
                    name: String::new(),
                    switch: true,
                });
            }
            Action::Rename(old) => {
                self.dialog = Some(Dialog::RenameBranch { repo, name: old.clone(), old });
            }
            Action::Delete(name) => {
                self.dialog = Some(Dialog::DeleteBranch { repo, name, force: false });
            }
            Action::DeleteRemote(name) => {
                self.dialog = Some(Dialog::confirm(repo, Op::DeleteRemoteBranch(name)));
            }
            Action::Publish(branch, remote) => self.run_op(repo, Op::Publish { branch, remote }),
            Action::SetUpstream(branch, upstream) => {
                self.run_op(repo, Op::SetUpstream { branch, upstream })
            }
            Action::Compare(name) => self.compare_with_current(name),
            Action::Merge(name) => self.request_merge(name),
            Action::Rebase(name) => {
                self.dialog = Some(Dialog::confirm(repo, Op::Rebase(name)));
            }
            Action::AddWorktree(name) => self.new_worktree(Some(name)),
            Action::OpenWorktree(path) => self.open_path(path),
            Action::ShowInGraph(name) => {
                self.view.log_options.current_branch = false;
                self.view.log_options.branch = Some(name);
                self.view.log_options.include_remotes = true;
                self.go(Page::Graph);
                self.request_log();
            }
            Action::ToggleFavorite(name) => {
                self.settings.toggle_favorite_branch(&repo, &name);
            }
            Action::OpenOnAzure(name) => {
                if let Some((_, az)) = &self.view.azure_repo {
                    let remote_names: Vec<String> = self
                        .view
                        .remote_list
                        .items()
                        .map(|rs| rs.iter().map(|r| r.name.clone()).collect())
                        .unwrap_or_default();
                    let refs: Vec<&str> = remote_names.iter().map(String::as_str).collect();
                    let branch = if name.contains('/') && refs.iter().any(|r| name.starts_with(&format!("{r}/"))) {
                        azure::strip_remote_prefix(&name, &refs)
                    } else {
                        name.as_str()
                    };
                    let url = az.branch_url(branch);
                    self.open_azure_url(&url);
                }
            }
            Action::OpenPrOnAzure(id) => {
                if let Some((_, az)) = &self.view.azure_repo {
                    let url = az.pull_request_url(id);
                    self.open_azure_url(&url);
                }
            }
            Action::CreatePr(name) => {
                if let Some((_, az)) = self.view.azure_repo.clone() {
                    let target = self
                        .view
                        .azure_overview
                        .items()
                        .and_then(|o| o.default_branch.clone())
                        .unwrap_or_else(|| "main".into());
                    let title = name.rsplit('/').next().unwrap_or(&name).replace(['-', '_'], " ");
                    let ids = azure::extract_work_item_ids(&format!("{name} {title}"))
                        .into_iter()
                        .map(|id| id.to_string())
                        .collect::<Vec<_>>()
                        .join(", ");
                    self.dialog = Some(Dialog::CreatePullRequest {
                        az,
                        source: name,
                        target,
                        title,
                        description: String::new(),
                        is_draft: false,
                        work_items: ids,
                    });
                }
            }
            Action::OpenOnGitHub(name) => {
                if let Some((_, gh)) = &self.view.github_repo {
                    let remote_names: Vec<String> = self
                        .view
                        .remote_list
                        .items()
                        .map(|list| list.iter().map(|r| r.name.clone()).collect())
                        .unwrap_or_default();
                    let refs: Vec<&str> = remote_names.iter().map(String::as_str).collect();
                    let branch = if name.contains('/') && refs.iter().any(|r| name.starts_with(&format!("{r}/"))) {
                        azure::strip_remote_prefix(&name, &refs)
                    } else {
                        name.as_str()
                    };
                    let url = gh.branch_url(branch);
                    self.open_github_url(&url);
                }
            }
            Action::OpenPrOnGitHub(id) => {
                if let Some((_, gh)) = &self.view.github_repo {
                    let url = gh.pull_request_url(id);
                    self.open_github_url(&url);
                }
            }
            Action::CreateGitHubPr(name) => {
                if let Some((_, gh)) = self.view.github_repo.clone() {
                    let target = self
                        .view
                        .github_overview
                        .items()
                        .and_then(|o| o.default_branch.clone())
                        .unwrap_or_else(|| "main".into());
                    let title = name.rsplit('/').next().unwrap_or(&name).replace(['-', '_'], " ");
                    self.dialog = Some(Dialog::CreateGitHubPr {
                        gh,
                        source: name,
                        target,
                        title,
                        description: String::new(),
                        is_draft: false,
                    });
                }
            }
        }
    }

    pub(crate) fn open_switcher(&mut self) {
        if self.selected().is_some() && self.dialog.is_none() {
            self.switcher = Some(Switcher::default());
        }
    }

    pub(crate) fn open_merge_switcher(&mut self) {
        if self.selected().is_some() && self.dialog.is_none() {
            self.switcher = Some(Switcher {
                mode: SwitcherMode::Merge,
                ..Default::default()
            });
        }
    }

    /// Type to filter, arrows to move, Enter to switch.
    pub(crate) fn switcher_ui(&mut self, ctx: &egui::Context) {
        let Some(mut switcher) = self.switcher.take() else {
            return;
        };
        let Some(repo) = self.selected().cloned() else {
            return;
        };
        let (up, down, enter) = ctx.input_mut(|i| {
            (
                i.consume_key(Modifiers::NONE, Key::ArrowUp),
                i.consume_key(Modifiers::NONE, Key::ArrowDown),
                i.consume_key(Modifiers::NONE, Key::Enter),
            )
        });
        let mut picked = None;
        let mut create = None;
        let id = egui::Id::unique("switcher");
        let area = egui::Modal::default_area(id).anchor(egui::Align2::CENTER_TOP, vec2(0.0, 90.0));
        let modal = egui::Modal::new(id)
            .area(area)
            .frame(crate::theme::modal_frame(ctx))
            .show(ctx, |ui| {
            ui.set_width(460.0);
            let p = Palette::of(ui);
            let hint = match switcher.mode {
                SwitcherMode::Checkout => "Switch to branch…",
                SwitcherMode::Merge => "Merge branch into current…",
            };
            let edit = ui.add(
                egui::TextEdit::singleline(&mut switcher.query)
                    .hint_text(hint)
                    .desired_width(f32::INFINITY)
                    .margin(egui::Margin::symmetric(8, 6)),
            );
            edit.request_focus();
            if edit.changed() {
                switcher.cursor = 0;
            }
            let needle = switcher.query.trim().to_lowercase();
            let mut rows: Vec<_> = self
                .view
                .branches
                .iter()
                .filter(|b| {
                    (switcher.mode != SwitcherMode::Merge || !b.is_current)
                        && b.name.to_lowercase().contains(&needle)
                })
                .collect();
            rows.sort_by_key(|b| (!self.settings.is_favorite_branch(&repo, &b.name), b.is_remote));
            // A last row creates a branch with the typed name.
            let typed = switcher.query.trim().to_owned();
            let offer_new = switcher.mode == SwitcherMode::Checkout
                && crate::ui::dialogs::valid_ref_name(&typed)
                && !self.view.branches.iter().any(|b| b.name == typed);
            let total = rows.len() + usize::from(offer_new);
            if up {
                switcher.cursor = switcher.cursor.saturating_sub(1);
            }
            if down {
                switcher.cursor += 1;
            }
            switcher.cursor = switcher.cursor.min(total.saturating_sub(1));
            let mut choose = |i: usize| match rows.get(i) {
                Some(b) => picked = Some((b.name.clone(), b.is_current)),
                None => create = Some(typed.clone()),
            };
            if enter && total > 0 {
                choose(switcher.cursor);
            }
            if total == 0 {
                ui.colored_label(p.text_dim, "No matching branch");
            }
            ui.spacing_mut().item_spacing.y = 0.0;
            let mut scroll = egui::ScrollArea::vertical().max_height(340.0);
            if up || down {
                let target = switcher.cursor as f32 * SWITCH_ROW - 150.0;
                scroll = scroll.vertical_scroll_offset(target.max(0.0));
            }
            scroll.show_rows(ui, SWITCH_ROW, total, |ui, range| {
                for i in range {
                    let (rect, response) = widgets::list_row(ui, SWITCH_ROW, i == switcher.cursor);
                    let response = response.pointer();
                    let pos = pos2(rect.left() + 10.0, rect.center().y);
                    let small = FontId::proportional(TextSize::SM);
                    match rows.get(i) {
                        Some(b) => {
                            let is_fav = self.settings.is_favorite_branch(&repo, &b.name);
                            let note = match (b.is_current, b.is_remote) {
                                (true, _) => "current",
                                (_, true) => "remote",
                                _ => "",
                            };
                            let star = if is_fav { "★ " } else { "" };
                            widgets::text_line(
                                ui.painter(),
                                pos,
                                rect.width() - 20.0,
                                &[
                                    (star, FontId::proportional(TextSize::MD), p.modified),
                                    (&b.name, FontId::proportional(TextSize::MD), p.text),
                                    ("   ", small.clone(), p.text_dim),
                                    (note, small, p.accent),
                                ],
                            );
                        }
                        None => widgets::text_line(
                            ui.painter(),
                            pos,
                            rect.width() - 20.0,
                            &[
                                ("Create branch  ", FontId::proportional(TextSize::MD), p.accent),
                                (&typed, semibold(TextSize::MD), p.text),
                            ],
                        ),
                    }
                    if response.clicked() {
                        choose(i);
                    }
                }
            });
            ui.add_space(Space::XS);
            let footer = match switcher.mode {
                SwitcherMode::Checkout => "Enter to switch  ·  Esc to cancel",
                SwitcherMode::Merge => "Enter to merge  ·  Esc to cancel",
            };
            ui.label(RichText::new(footer).small().color(p.text_dim));
        });

        if let Some((name, current)) = picked {
            match switcher.mode {
                SwitcherMode::Checkout => {
                    if !current {
                        self.request_checkout(name);
                    }
                }
                SwitcherMode::Merge => {
                    if !current {
                        self.request_merge(name);
                    }
                }
            }
        } else if let Some(name) = create {
            self.run_op(repo, Op::CreateBranch { name, start: "HEAD".into() });
        } else if !modal.should_close() {
            self.switcher = Some(switcher);
        }
    }
}
