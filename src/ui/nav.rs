//! Navigation of the main panel: the management pages and the feature views laid over them.
use crate::app::App;
use crate::git::{self, GitResult};
use crate::model::{ChangeKind, FileChange};
use crate::theme::Palette;
use crate::ui::dialogs::Dialog;
use crate::ui::features::{
    BlameView, ConflictEditor, DiffTool, Feature, FeatureEvent, HistoryView, RebaseEditor,
    ReflogView,
};
use crate::ui::jobs::Data;
use crate::ui::toasts::ToastKind;
use crate::ui::widgets;
use egui::Stroke;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum Page {
    #[default]
    Graph,
    Branches,
    Compare,
    Stashes,
    Worktrees,
    Remotes,
    Submodules,
    Files,
    Azure,
    GitHub,
}

/// What an open feature view shows; used to highlight rows and to follow file moves.
#[derive(Clone, PartialEq)]
pub enum OverlayKind {
    Working { path: String, staged: bool, change: ChangeKind },
    CommitFile { hash: String, path: String },
    RangeFile { from: String, to: String, path: String },
    Other,
}

#[derive(Clone)]
pub enum OverlayFilesSource {
    Working { staged: bool },
    Commit(String),
    Range { from: String, to: String },
}

#[derive(Clone)]
pub struct OverlayFileList {
    pub files: Vec<FileChange>,
    pub index: usize,
    pub source: OverlayFilesSource,
}

pub struct Overlay {
    pub kind: OverlayKind,
    view: Box<dyn Feature>,
}

impl Overlay {
    pub fn has_unsaved_work(&self) -> bool {
        self.view.has_unsaved_work()
    }
}

/// Data of one page, loaded on a worker. Old content stays visible while reloading.
pub struct Slot<T> {
    generation: u64,
    pub loading: bool,
    pub data: Option<GitResult<T>>,
}

impl<T> Default for Slot<T> {
    fn default() -> Self {
        Slot { generation: 0, loading: false, data: None }
    }
}

impl<T> Slot<T> {
    pub fn start(&mut self, generation: u64) {
        self.generation = generation;
        self.loading = true;
    }

    /// Stale answers are dropped.
    pub fn accept(&mut self, generation: u64, data: GitResult<T>) -> bool {
        let current = self.generation == generation;
        if current {
            self.loading = false;
            self.data = Some(data);
        }
        current
    }

    pub fn items(&self) -> Option<&T> {
        self.data.as_ref()?.as_ref().ok()
    }
}

/// Draws the loading / error state of a slot; returns the data when there is some.
pub fn slot_content<'a, T>(ui: &mut egui::Ui, slot: &'a Slot<T>) -> Option<&'a T> {
    match &slot.data {
        Some(Ok(data)) => Some(data),
        Some(Err(e)) => {
            widgets::empty_state(ui, "Could not read the repository", e);
            None
        }
        None => {
            ui.centered_and_justified(|ui| ui.spinner());
            None
        }
    }
}

impl App {
    pub(crate) fn has_unsaved_work(&self) -> bool {
        self.view.overlay.as_ref().is_some_and(Overlay::has_unsaved_work)
    }

    /// Everything that drops the open view goes through here: `then` runs right away,
    /// or after the user agreed to lose what they did in the view.
    pub(crate) fn leaving(&mut self, then: impl FnOnce(&mut App) + 'static) {
        if self.has_unsaved_work() {
            self.dialog = Some(Dialog::Leave(Box::new(then)));
        } else {
            then(self);
        }
    }

    fn switch_page_raw(&mut self, page: Page) {
        self.page = page;
        self.view.overlay = None;
        self.view.overlay_files = None;
        self.view.details = None;
        self.view.graph.clear_selection();
        self.reload_page();
    }

    pub(crate) fn go(&mut self, page: Page) {
        self.leaving(move |app| {
            if app.page != page {
                app.view.nav_back.push(app.page);
                if app.view.nav_back.len() > 30 {
                    app.view.nav_back.remove(0);
                }
                app.view.nav_forward.clear();
            }
            app.switch_page_raw(page);
        });
    }

    pub(crate) fn nav_back(&mut self) {
        if self.view.overlay.is_some() {
            self.close_overlay();
            return;
        }
        if self.view.nav_back.is_empty() {
            return;
        }
        self.leaving(|app| {
            if let Some(prev) = app.view.nav_back.pop() {
                app.view.nav_forward.push(app.page);
                app.switch_page_raw(prev);
            }
        });
    }

    pub(crate) fn nav_forward(&mut self) {
        if self.view.nav_forward.is_empty() {
            return;
        }
        self.leaving(|app| {
            if let Some(next) = app.view.nav_forward.pop() {
                app.view.nav_back.push(app.page);
                app.switch_page_raw(next);
            }
        });
    }

    pub(crate) fn close_overlay(&mut self) {
        self.leaving(|app| {
            app.view.overlay = None;
            app.view.overlay_files = None;
        });
    }

    /// Re-read what the visible page shows.
    pub(crate) fn reload_page(&mut self) {
        let Some(repo) = self.selected().cloned() else {
            return;
        };
        match self.page {
            Page::Graph => {}
            Page::Branches => {
                let id = self.id();
                self.view.branch_list.start(id);
                self.jobs.load(id, move || {
                    Data::Branches(git::branch_details(&repo).and_then(|mut list| {
                        // Current first, then local, then by last activity.
                        list.sort_by_key(|b| {
                            (b.is_remote, !b.is_current, std::cmp::Reverse(b.timestamp))
                        });
                        Ok((list, git::remote_list(&repo)?))
                    }))
                });
            }
            Page::Compare => self.request_comparison(),
            Page::Stashes => self.load_stashes(),
            Page::Worktrees => {
                let id = self.id();
                self.view.worktree_list.start(id);
                self.jobs.load(id, move || Data::Worktrees(git::worktrees(&repo)));
            }
            Page::Remotes => {
                let id = self.id();
                self.view.remote_list.start(id);
                self.jobs.load(id, move || Data::Remotes(git::remote_list(&repo)));
            }
            Page::Submodules => self.load_submodules(),
            Page::Files => self.load_repo_files(),
            Page::Azure => {
                if self.view.azure_overview.data.is_none() {
                    self.refresh_azure();
                }
            }
            Page::GitHub => {
                if self.view.github_overview.data.is_none() {
                    self.refresh_github();
                }
            }
        }
    }

    pub(crate) fn load_submodules(&mut self) {
        let Some(repo) = self.selected().cloned() else {
            return;
        };
        let id = self.id();
        self.view.submodule_list.start(id);
        self.jobs.load(id, move || Data::Submodules(git::submodules(&repo)));
    }

    pub(crate) fn load_repo_files(&mut self) {
        let Some(repo) = self.selected().cloned() else {
            return;
        };
        let id = self.id();
        self.view.repo_files.start(id);
        self.jobs.load(id, move || Data::RepoFiles(git::repo_files(&repo)));
    }

    pub(crate) fn load_stashes(&mut self) {
        let Some(repo) = self.selected().cloned() else {
            return;
        };
        let id = self.id();
        self.view.stash_list.start(id);
        self.jobs.load(id, move || Data::Stashes(git::stashes(&repo)));
    }

    pub(crate) fn on_loaded(&mut self, generation: u64, data: Data) {
        let view = &mut self.view;
        match data {
            Data::Branches(d) => {
                view.branch_list.accept(generation, d);
            }
            Data::Stashes(d) => {
                if view.stash_list.accept(generation, d) {
                    self.keep_stash_selection();
                }
            }
            Data::StashFiles(d) => {
                view.stash_files.accept(generation, d);
            }
            Data::Worktrees(d) => {
                view.worktree_list.accept(generation, d);
            }
            Data::Remotes(d) => {
                view.remote_list.accept(generation, d);
            }
            Data::Submodules(d) => {
                view.submodule_list.accept(generation, d);
            }
            Data::RepoFiles(d) => {
                if view.repo_files.accept(generation, d) {
                    view.files.invalidate_tree();
                }
            }
            Data::Comparison(d) => {
                if view.compare.result.accept(generation, d) {
                    view.compare.on_comparison_loaded(&self.ctx);
                }
            }
            Data::CompareCommitFiles(d) => {
                if view.compare.commit_files.accept(generation, d) {
                    view.compare.on_commit_files_loaded(&self.ctx);
                }
            }
            Data::MergePreview(d) => {
                if let Some(dialog) = &mut self.dialog {
                    dialog.set_preview(generation, d);
                }
            }
            Data::AzureOverview(d) => {
                if view.azure_overview.accept(generation, d) && view.azure_overview.items().is_some() {
                    view.azure_pr_comment_counts.clear();
                    view.azure_pr_comment_counts_pending.clear();
                    view.azure_pr_comment_counts_min_gen = generation;
                }
            }
            Data::AzurePrList(d) => {
                if view.azure_pr_list.accept(generation, d) && view.azure_pr_list.items().is_some() {
                    view.azure_pr_comment_counts.clear();
                    view.azure_pr_comment_counts_pending.clear();
                    view.azure_pr_comment_counts_min_gen = generation;
                }
            }
            Data::AzurePrThreads { pr_id, result } => {
                if let Ok(threads) = &result {
                    let count: usize = threads.iter().map(|t| t.comments.len()).sum();
                    view.azure_pr_comment_counts.insert(pr_id, count);
                    view.azure_pr_comment_counts_pending.remove(&pr_id);
                }
                if view.azure_pr_selected == Some(pr_id) {
                    view.azure_pr_threads.accept(generation, result);
                }
            }
            Data::AzurePrCommentCounts(counts) => {
                if generation > view.azure_pr_comment_counts_min_gen {
                    for (pr_id, count) in counts {
                        view.azure_pr_comment_counts.insert(pr_id, count);
                        view.azure_pr_comment_counts_pending.remove(&pr_id);
                    }
                }
            }
            Data::AzureWorkItems(d) => {
                view.azure_work_items.accept(generation, d);
            }
            Data::GitHubOverview(d) => {
                view.github_overview.accept(generation, d);
            }
            Data::GitHubPrList(d) => {
                view.github_pr_list.accept(generation, d);
            }
            Data::GitHubPrComments { pr_number, result } => {
                if view.github_pr_selected == Some(pr_number) {
                    view.github_pr_comments.accept(generation, result);
                }
            }
            Data::GitHubWorkflowRuns(d) => {
                view.github_workflow_runs.accept(generation, d);
            }
            Data::GitHubIssues(d) => {
                view.github_issues.accept(generation, d);
            }
        }
    }

    pub(crate) fn open_overlay(&mut self, kind: OverlayKind, view: impl Feature + 'static) {
        self.open_boxed_overlay(kind, Box::new(view));
    }

    pub(crate) fn open_boxed_overlay(&mut self, kind: OverlayKind, view: Box<dyn Feature>) {
        let overlay = Overlay { kind, view };
        self.leaving(move |app| app.view.overlay = Some(overlay));
    }

    pub(crate) fn refresh_overlay(&mut self) {
        if let Some(overlay) = &mut self.view.overlay {
            overlay.view.refresh();
        }
    }

    /// A file of the change lists: conflicts open the merge editor, the rest the diff.
    pub(crate) fn open_change(&mut self, change: FileChange, staged: bool) {
        let Some(repo) = self.selected().cloned() else {
            return;
        };
        if change.kind == ChangeKind::Conflicted {
            self.open_conflicts(Some(change.path));
            return;
        }
        let list = self.selected_status().map(|s| {
            let files: Vec<FileChange> = if staged {
                s.staged.clone()
            } else {
                s.unstaged.iter().filter(|c| c.kind != ChangeKind::Conflicted).cloned().collect()
            };
            let index = files.iter().position(|f| f.path == change.path).unwrap_or(0);
            OverlayFileList { files, index, source: OverlayFilesSource::Working { staged } }
        });
        let kind =
            OverlayKind::Working { path: change.path.clone(), staged, change: change.kind };
        let view = DiffTool::working(repo, change, staged, &self.ctx);
        self.open_overlay(kind, view);
        self.view.overlay_files = list;
    }

    pub(crate) fn open_conflicts(&mut self, path: Option<String>) {
        if let Some(repo) = self.selected().cloned() {
            let view = ConflictEditor::new(repo, path, &self.ctx);
            self.open_overlay(OverlayKind::Other, view);
            self.view.overlay_files = None;
        }
    }

    pub(crate) fn open_readonly(&mut self, change: FileChange, source: git::DiffSource) {
        let Some(repo) = self.selected().cloned() else {
            return;
        };
        let kind = match &source {
            git::DiffSource::Commit(hash) => {
                OverlayKind::CommitFile { hash: hash.clone(), path: change.path.clone() }
            }
            git::DiffSource::Range(from, to) => OverlayKind::RangeFile {
                from: from.clone(),
                to: to.clone(),
                path: change.path.clone(),
            },
            _ => OverlayKind::Other,
        };
        let view = DiffTool::readonly(repo, change, source, &self.ctx);
        self.open_overlay(kind, view);
        self.view.overlay_files = None;
    }

    pub(crate) fn open_readonly_in_list(
        &mut self,
        files: Vec<FileChange>,
        index: usize,
        hash: String,
    ) {
        let Some(mut file) = files.get(index).cloned() else {
            return;
        };
        let mut diff_hash = hash.clone();
        if file.kind == ChangeKind::Untracked {
            diff_hash.push_str("^3");
            file.kind = ChangeKind::Added;
        }
        self.open_readonly(file, git::DiffSource::Commit(diff_hash));
        self.view.overlay_files = Some(OverlayFileList {
            files,
            index,
            source: OverlayFilesSource::Commit(hash),
        });
    }

    pub(crate) fn open_range_in_list(
        &mut self,
        files: Vec<FileChange>,
        index: usize,
        from: String,
        to: String,
    ) {
        let Some(file) = files.get(index).cloned() else {
            return;
        };
        self.open_readonly(file, git::DiffSource::Range(from.clone(), to.clone()));
        self.view.overlay_files = Some(OverlayFileList {
            files,
            index,
            source: OverlayFilesSource::Range { from, to },
        });
    }

    fn step_overlay_file(&mut self, delta: isize) {
        let Some(list) = self.view.overlay_files.clone() else {
            return;
        };
        let next = list.index as isize + delta;
        if next < 0 || next as usize >= list.files.len() {
            return;
        }
        let next = next as usize;
        match list.source {
            OverlayFilesSource::Working { staged } => {
                let file = list.files[next].clone();
                self.open_change(file, staged);
            }
            OverlayFilesSource::Commit(hash) => {
                self.open_readonly_in_list(list.files, next, hash);
            }
            OverlayFilesSource::Range { from, to } => {
                self.open_range_in_list(list.files, next, from, to);
            }
        }
    }

    pub(crate) fn open_history(&mut self, path: String) {
        if let Some(repo) = self.selected().cloned() {
            let view = HistoryView::new(repo, path, &self.ctx);
            self.open_overlay(OverlayKind::Other, view);
        }
    }

    pub(crate) fn open_blame(&mut self, path: String, rev: Option<String>) {
        if let Some(repo) = self.selected().cloned() {
            let view = BlameView::new(repo, path, rev, &self.ctx);
            self.open_overlay(OverlayKind::Other, view);
        }
    }

    pub(crate) fn open_rebase(&mut self, base: String) {
        if let Some(repo) = self.selected().cloned() {
            let view = RebaseEditor::new(repo, base, &self.ctx);
            self.open_overlay(OverlayKind::Other, view);
        }
    }

    pub(crate) fn open_reflog(&mut self) {
        if let Some(repo) = self.selected().cloned() {
            let view = ReflogView::new(repo, &self.ctx);
            self.open_overlay(OverlayKind::Other, view);
        }
    }

    /// Draw the open feature view and act on what it reports.
    pub(crate) fn overlay_ui(&mut self, ui: &mut egui::Ui) {
        if self.view.overlay.is_none() {
            return;
        }

        // Sync diff-split toggle from DiffTool back into SQLite settings.
        if let Some(split) = ui.ctx().data(|d| d.get_temp::<bool>(egui::Id::unique("diff-split")))
            && split != self.settings.diff_side_by_side
        {
            self.settings.set_diff_side_by_side(split);
        }

        let mut step: Option<isize> = None;
        if let Some(list) = &self.view.overlay_files
            && list.files.len() > 1
        {
            let prev_b = self.settings.binding(crate::settings_db::ShortcutAction::DiffPrevFile);
            let next_b = self.settings.binding(crate::settings_db::ShortcutAction::DiffNextFile);
            if ui.ctx().input_mut(|i| i.consume_key(prev_b.modifiers, prev_b.key)) {
                step = Some(-1);
            } else if ui.ctx().input_mut(|i| i.consume_key(next_b.modifiers, next_b.key)) {
                step = Some(1);
            }

            let p = Palette::of(ui);
            egui::Frame::new()
                .fill(p.sidebar_bg)
                .inner_margin(egui::Margin::symmetric(12, 4))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        let has_prev = list.index > 0;
                        let has_next = list.index + 1 < list.files.len();
                        if ui
                            .add_enabled(has_prev, egui::Button::new("◀ Prev file"))
                            .on_hover_text(format!("Previous file ({})", prev_b.format()))
                            .clicked()
                        {
                            step = Some(-1);
                        }
                        if ui
                            .add_enabled(has_next, egui::Button::new("Next file ▶"))
                            .on_hover_text(format!("Next file ({})", next_b.format()))
                            .clicked()
                        {
                            step = Some(1);
                        }
                        ui.label(
                            egui::RichText::new(format!(
                                "File {} / {}",
                                list.index + 1,
                                list.files.len()
                            ))
                            .color(p.text_dim),
                        );
                    });
                });
            let y = ui.min_rect().bottom();
            ui.painter().hline(ui.max_rect().x_range(), y, Stroke::new(1.0, p.border));
        }

        let Some(overlay) = &mut self.view.overlay else {
            return;
        };
        match overlay.view.show(ui) {
            FeatureEvent::None => {}
            FeatureEvent::Close => {
                self.view.overlay = None;
                self.view.overlay_files = None;
            }
            FeatureEvent::Changed => {
                if let Some(repo) = self.selected().cloned() {
                    self.request_status(&repo);
                    self.reload_history();
                    self.reload_page();
                }
            }
            FeatureEvent::Toast { error, text } => {
                let kind = if error { ToastKind::Error } else { ToastKind::Success };
                let (title, body) = text.split_once('\n').unwrap_or((&text, ""));
                self.toasts.push(kind, title, body);
            }
            FeatureEvent::Open(view) => {
                self.view.overlay = Some(Overlay { kind: OverlayKind::Other, view });
                self.view.overlay_files = None;
            }
        }

        if let Some(delta) = step {
            self.step_overlay_file(delta);
        }
    }

    /// The tab strip under the repository name.
    pub(crate) fn tabs_ui(&mut self, ui: &mut egui::Ui) {
        let p = Palette::of(ui);
        let stashes = self.view.stash_list.items().map_or(0, Vec::len);
        let submodules = self.view.submodule_list.items().map_or(0, Vec::len);
        let mut target = None;
        let mut reflog = false;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            for (page, label, count) in [
                (Page::Graph, "History", 0),
                (Page::Branches, "Branches", 0),
                (Page::Compare, "Compare", 0),
                (Page::Stashes, "Stashes", stashes),
                (Page::Worktrees, "Worktrees", 0),
                (Page::Submodules, "Submodules", submodules),
                (Page::Remotes, "Remotes", 0),
                (Page::Files, "Files", 0),
            ] {
                if widgets::tab(ui, label, count, self.page == page).clicked() {
                    target = Some(page);
                }
            }
            if self.view.azure_repo.is_some() {
                let pr_count = self
                    .view
                    .azure_overview
                    .items()
                    .map_or(0, |o| o.pull_requests.len());
                if widgets::tab(ui, "Azure DevOps", pr_count, self.page == Page::Azure).clicked() {
                    target = Some(Page::Azure);
                }
            }
            if self.view.github_repo.is_some() {
                let pr_count = self
                    .view
                    .github_overview
                    .items()
                    .map_or(0, |o| o.open_prs.len());
                if widgets::tab(ui, "GitHub", pr_count, self.page == Page::GitHub).clicked() {
                    target = Some(Page::GitHub);
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                reflog = ui
                    .button("Reflog")
                    .on_hover_text("Where HEAD has been; recover lost commits")
                    .clicked();
                let uninit = self
                    .view
                    .submodule_list
                    .items()
                    .map_or(0, |list| {
                        list.iter()
                            .filter(|s| s.state == crate::git::SubmoduleState::Uninitialized)
                            .count()
                    });
                if uninit > 0
                    && let Some(repo) = self.selected().cloned()
                    && ui
                        .button(
                            egui::RichText::new(format!("Init submodules ({uninit})"))
                                .color(p.modified),
                        )
                        .on_hover_text("git submodule update --init --recursive")
                        .clicked()
                {
                    self.run_op(
                        repo,
                        crate::ui::jobs::Op::SubmoduleUpdate {
                            path: None,
                            init: true,
                            recursive: true,
                            remote: false,
                            force: false,
                        },
                    );
                }
            });
        });
        let y = ui.min_rect().bottom();
        ui.painter().hline(ui.max_rect().x_range(), y, Stroke::new(1.0, p.border));
        if let Some(page) = target {
            self.go(page);
        }
        if reflog {
            self.open_reflog();
        }
    }
}
