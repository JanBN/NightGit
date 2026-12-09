//! Navigation of the main panel: the management pages and the feature views laid over them.
use crate::theme::Space;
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
    Commits,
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

/// Abbreviates a full hash; branch and tag names stay whole.
fn short_rev(rev: &str) -> &str {
    let is_hash = rev.len() >= 40 && rev.bytes().take(40).all(|b| b.is_ascii_hexdigit());
    if is_hash { &rev[..7] } else { rev }
}

/// An open diff view shown as a tab in the repository tab strip.
pub struct DiffTab {
    pub kind: OverlayKind,
    pub view: Box<dyn Feature>,
    pub files: Option<OverlayFileList>,
    pub preview: bool,
}

impl DiffTab {
    pub fn has_unsaved_work(&self) -> bool {
        self.view.has_unsaved_work()
    }

    pub fn title(&self) -> &str {
        let path = match &self.kind {
            OverlayKind::Working { path, .. }
            | OverlayKind::CommitFile { path, .. }
            | OverlayKind::RangeFile { path, .. } => path.as_str(),
            OverlayKind::Other => return "Diff",
        };
        path.rsplit('/').next().unwrap_or(path)
    }

    /// Repo-relative path and the commit to look at (`None` = working tree).
    fn file_target(&self) -> Option<(&str, Option<&str>)> {
        match &self.kind {
            OverlayKind::Working { path, .. } => Some((path.as_str(), None)),
            OverlayKind::CommitFile { hash, path } => Some((path.as_str(), Some(hash.as_str()))),
            OverlayKind::RangeFile { to, path, .. } => Some((path.as_str(), Some(to.as_str()))),
            OverlayKind::Other => None,
        }
    }

    pub fn tooltip(&self) -> String {
        let base = match &self.kind {
            OverlayKind::Working { path, staged: true, .. } => format!("{path} (Staged)"),
            OverlayKind::Working { path, staged: false, .. } => format!("{path} (Unstaged)"),
            OverlayKind::CommitFile { hash, path } => {
                format!("{path} (@ {})", short_rev(hash))
            }
            OverlayKind::RangeFile { from, to, path } => {
                format!("{path} ({}..{})", short_rev(from), short_rev(to))
            }
            OverlayKind::Other => "Diff".to_owned(),
        };
        if self.preview {
            format!("{base}\nPreview tab — double-click to keep open")
        } else {
            base
        }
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
    pub(crate) fn active_overlay_kind(&self) -> Option<&OverlayKind> {
        if let Some(overlay) = &self.view.overlay {
            Some(&overlay.kind)
        } else if let Some(idx) = self.view.active_diff_tab {
            self.view.diff_tabs.get(idx).map(|t| &t.kind)
        } else {
            None
        }
    }

    pub(crate) fn has_active_view(&self) -> bool {
        self.view.overlay.is_some() || self.view.active_diff_tab.is_some()
    }

    pub(crate) fn has_unsaved_work(&self) -> bool {
        self.view.overlay.as_ref().is_some_and(Overlay::has_unsaved_work)
    }

    /// Like [`Self::has_unsaved_work`], but including the background diff tabs.
    pub(crate) fn has_unsaved_work_in_repo(&self) -> bool {
        self.has_unsaved_work() || self.view.diff_tabs.iter().any(DiffTab::has_unsaved_work)
    }

    /// For everything that drops the whole repository view, diff tabs included.
    pub(crate) fn leaving_repo(&mut self, then: impl FnOnce(&mut App) + 'static) {
        if self.has_unsaved_work_in_repo() {
            self.dialog = Some(Dialog::Leave(Box::new(move |app| {
                // `then` may check again: nothing must be left to ask about.
                app.view.diff_tabs.clear();
                app.view.active_diff_tab = None;
                then(app);
            })));
        } else {
            then(self);
        }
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
        self.view.active_diff_tab = None;
        self.view.details = None;
        self.view.graph.clear_selection();
        self.reload_page();
    }

    pub(crate) fn go(&mut self, page: Page) {
        self.leaving(move |app| {
            if app.page != page || app.view.active_diff_tab.is_some() {
                if app.page != page {
                    app.view.nav_back.push(app.page);
                    if app.view.nav_back.len() > 30 {
                        app.view.nav_back.remove(0);
                    }
                    app.view.nav_forward.clear();
                }
            }
            app.switch_page_raw(page);
        });
    }

    pub(crate) fn nav_back(&mut self) {
        if self.view.overlay.is_some() {
            self.close_overlay();
            return;
        }
        if self.view.active_diff_tab.is_some() {
            self.view.active_diff_tab = None;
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
            Page::Graph | Page::Commits => {}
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
            Data::Search(d) => {
                view.search_results.accept(generation, d);
            }
            Data::Work(d) => {
                if let Some(work) = &mut self.work {
                    work.accept(generation, d);
                }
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
                    view.azure_pr_comment_counts_failed.clear();
                    view.azure_pr_comment_counts_min_gen = generation;
                }
            }
            Data::AzurePrList(d) => {
                if view.azure_pr_list.accept(generation, d) && view.azure_pr_list.items().is_some() {
                    view.azure_pr_comment_counts.clear();
                    view.azure_pr_comment_counts_pending.clear();
                    view.azure_pr_comment_counts_failed.clear();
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
                        view.azure_pr_comment_counts_pending.remove(&pr_id);
                        match count {
                            Some(count) => {
                                view.azure_pr_comment_counts.insert(pr_id, count);
                                view.azure_pr_comment_counts_failed.remove(&pr_id);
                            }
                            None => {
                                view.azure_pr_comment_counts_failed
                                    .insert(pr_id, std::time::Instant::now());
                            }
                        }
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
        for tab in &mut self.view.diff_tabs {
            tab.view.refresh();
        }
    }

    pub(crate) fn open_diff_tab(
        &mut self,
        kind: OverlayKind,
        view: Box<dyn Feature>,
        files: Option<OverlayFileList>,
        force_new_tab: bool,
    ) {
        self.leaving(move |app| {
            app.view.overlay = None;
            app.view.overlay_files = None;

            if let Some(existing) = app.view.diff_tabs.iter().position(|t| t.kind == kind) {
                app.view.active_diff_tab = Some(existing);
                app.view.scroll_to_active_diff_tab = true;
                if force_new_tab || app.settings.open_diffs_in_new_tab {
                    app.view.diff_tabs[existing].preview = false;
                }
                if files.is_some() {
                    app.view.diff_tabs[existing].files = files;
                }
                return;
            }

            let permanent = force_new_tab || app.settings.open_diffs_in_new_tab;
            if !permanent
                && let Some(p_idx) = app.view.diff_tabs.iter().position(|t| t.preview)
            {
                app.view.diff_tabs[p_idx] = DiffTab { kind, view, files, preview: true };
                app.view.active_diff_tab = Some(p_idx);
                app.view.scroll_to_active_diff_tab = true;
                return;
            }

            app.view.diff_tabs.push(DiffTab { kind, view, files, preview: !permanent });
            app.view.active_diff_tab = Some(app.view.diff_tabs.len() - 1);
            app.view.scroll_to_active_diff_tab = true;
        });
    }

    /// Ctrl+W: closes the open diff / feature view or the file of the Files page and
    /// returns to the page it was opened from. False when there is nothing like that.
    pub(crate) fn close_file_view(&mut self) -> bool {
        if self.view.overlay.is_some() {
            self.close_overlay();
        } else if let Some(idx) = self.view.active_diff_tab {
            self.close_diff_tab_inner(idx, true);
        } else if self.page == Page::Files && self.view.files.selected_file.is_some() {
            self.view.files.selected_file = None;
            if self.view.nav_back.is_empty() {
                self.go(Page::Graph);
            } else {
                self.nav_back();
            }
        } else {
            return false;
        }
        true
    }

    pub(crate) fn close_diff_tab(&mut self, idx: usize) {
        self.close_diff_tab_inner(idx, false);
    }

    /// `back`: when the active tab goes, show the page again and not the next diff tab.
    fn close_diff_tab_inner(&mut self, idx: usize, back: bool) {
        let Some(tab) = self.view.diff_tabs.get(idx) else {
            return;
        };
        let remove = move |app: &mut App| {
            if idx < app.view.diff_tabs.len() {
                app.view.diff_tabs.remove(idx);
                app.view.active_diff_tab = match app.view.active_diff_tab {
                    Some(active) if active == idx => {
                        if back || app.view.diff_tabs.is_empty() {
                            None
                        } else {
                            Some(idx.min(app.view.diff_tabs.len() - 1))
                        }
                    }
                    Some(active) if active > idx => Some(active - 1),
                    other => other,
                };
            }
        };
        if tab.has_unsaved_work() {
            self.dialog = Some(Dialog::Leave(Box::new(remove)));
        } else {
            remove(self);
        }
    }

    pub(crate) fn close_other_diff_tabs(&mut self, keep: usize) {
        if keep >= self.view.diff_tabs.len() {
            return;
        }
        let has_unsaved = self
            .view
            .diff_tabs
            .iter()
            .enumerate()
            .any(|(i, t)| i != keep && t.has_unsaved_work());
        let apply = move |app: &mut App| {
            if keep < app.view.diff_tabs.len() {
                let kept = app.view.diff_tabs.swap_remove(keep);
                app.view.diff_tabs.clear();
                app.view.diff_tabs.push(kept);
                app.view.active_diff_tab = Some(0);
            }
        };
        if has_unsaved {
            self.dialog = Some(Dialog::Leave(Box::new(apply)));
        } else {
            apply(self);
        }
    }

    pub(crate) fn close_all_diff_tabs(&mut self) {
        let has_unsaved = self.view.diff_tabs.iter().any(DiffTab::has_unsaved_work);
        let apply = |app: &mut App| {
            app.view.diff_tabs.clear();
            app.view.active_diff_tab = None;
        };
        if has_unsaved {
            self.dialog = Some(Dialog::Leave(Box::new(apply)));
        } else {
            apply(self);
        }
    }

    /// A file of the change lists: conflicts open the merge editor, the rest the diff.
    pub(crate) fn open_change(&mut self, change: FileChange, staged: bool) {
        self.open_change_in_tab(change, staged, false);
    }

    pub(crate) fn open_change_in_tab(
        &mut self,
        change: FileChange,
        staged: bool,
        force_new_tab: bool,
    ) {
        let Some(repo) = self.selected().cloned() else {
            return;
        };
        if change.kind == ChangeKind::Conflicted {
            self.open_conflicts(Some(change.path));
            return;
        }
        let amend = self.repos.get(&repo).is_some_and(|s| s.amend);
        let list = self.repos.get(&repo).and_then(|state| {
            let s = state.status.as_ref()?;
            let files: Vec<FileChange> = if staged {
                state.effective_staged(s).to_vec()
            } else {
                s.unstaged.iter().filter(|c| c.kind != ChangeKind::Conflicted).cloned().collect()
            };
            let index = files.iter().position(|f| f.path == change.path).unwrap_or(0);
            Some(OverlayFileList { files, index, source: OverlayFilesSource::Working { staged } })
        });
        let kind =
            OverlayKind::Working { path: change.path.clone(), staged, change: change.kind };
        let view = DiffTool::working_amend(repo, change, staged, amend, &self.ctx);
        self.open_diff_tab(kind, Box::new(view), list, force_new_tab);
    }

    pub(crate) fn open_conflicts(&mut self, path: Option<String>) {
        if let Some(repo) = self.selected().cloned() {
            let view = ConflictEditor::new(repo, path, &self.ctx);
            self.open_overlay(OverlayKind::Other, view);
            self.view.overlay_files = None;
        }
    }

    pub(crate) fn open_readonly(&mut self, change: FileChange, source: git::DiffSource) {
        self.open_readonly_in_tab(change, source, false);
    }

    pub(crate) fn open_readonly_in_tab(
        &mut self,
        change: FileChange,
        source: git::DiffSource,
        force_new_tab: bool,
    ) {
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
        self.open_diff_tab(kind, Box::new(view), None, force_new_tab);
    }

    pub(crate) fn open_readonly_in_list(
        &mut self,
        files: Vec<FileChange>,
        index: usize,
        hash: String,
    ) {
        self.open_readonly_in_list_in_tab(files, index, hash, false);
    }

    pub(crate) fn open_readonly_in_list_in_tab(
        &mut self,
        files: Vec<FileChange>,
        index: usize,
        hash: String,
        force_new_tab: bool,
    ) {
        let Some(mut file) = files.get(index).cloned() else {
            return;
        };
        let Some(repo) = self.selected().cloned() else {
            return;
        };
        let mut diff_hash = hash.clone();
        if file.kind == ChangeKind::Untracked {
            diff_hash.push_str("^3");
            file.kind = ChangeKind::Added;
        }
        let kind = OverlayKind::CommitFile { hash: diff_hash.clone(), path: file.path.clone() };
        let view = DiffTool::readonly(repo, file, git::DiffSource::Commit(diff_hash), &self.ctx);
        let list = Some(OverlayFileList {
            files,
            index,
            source: OverlayFilesSource::Commit(hash),
        });
        self.open_diff_tab(kind, Box::new(view), list, force_new_tab);
    }

    pub(crate) fn open_range_in_list(
        &mut self,
        files: Vec<FileChange>,
        index: usize,
        from: String,
        to: String,
    ) {
        self.open_range_in_list_in_tab(files, index, from, to, false);
    }

    pub(crate) fn open_range_in_list_in_tab(
        &mut self,
        files: Vec<FileChange>,
        index: usize,
        from: String,
        to: String,
        force_new_tab: bool,
    ) {
        let Some(file) = files.get(index).cloned() else {
            return;
        };
        let Some(repo) = self.selected().cloned() else {
            return;
        };
        let kind = OverlayKind::RangeFile {
            from: from.clone(),
            to: to.clone(),
            path: file.path.clone(),
        };
        let view = DiffTool::readonly(
            repo,
            file,
            git::DiffSource::Range(from.clone(), to.clone()),
            &self.ctx,
        );
        let list = Some(OverlayFileList {
            files,
            index,
            source: OverlayFilesSource::Range { from, to },
        });
        self.open_diff_tab(kind, Box::new(view), list, force_new_tab);
    }

    fn step_overlay_file(&mut self, delta: isize) {
        if let Some(tab_idx) = self.view.active_diff_tab
            && self.view.overlay.is_none()
        {
            let Some(list) = self.view.diff_tabs.get(tab_idx).and_then(|t| t.files.clone()) else {
                return;
            };
            let next = list.index as isize + delta;
            if next < 0 || next as usize >= list.files.len() {
                return;
            }
            let next = next as usize;
            let Some(repo) = self.selected().cloned() else {
                return;
            };
            let (kind, view, new_source) = match list.source.clone() {
                OverlayFilesSource::Working { staged } => {
                    let amend = self.repos.get(&repo).is_some_and(|s| s.amend);
                    let file = list.files[next].clone();
                    let kind = OverlayKind::Working {
                        path: file.path.clone(),
                        staged,
                        change: file.kind,
                    };
                    let view =
                        Box::new(DiffTool::working_amend(repo, file, staged, amend, &self.ctx))
                            as Box<dyn Feature>;
                    (kind, view, OverlayFilesSource::Working { staged })
                }
                OverlayFilesSource::Commit(hash) => {
                    let mut file = list.files[next].clone();
                    let mut diff_hash = hash.clone();
                    if file.kind == ChangeKind::Untracked {
                        diff_hash.push_str("^3");
                        file.kind = ChangeKind::Added;
                    }
                    let kind =
                        OverlayKind::CommitFile { hash: diff_hash.clone(), path: file.path.clone() };
                    let view = Box::new(DiffTool::readonly(
                        repo,
                        file,
                        git::DiffSource::Commit(diff_hash),
                        &self.ctx,
                    )) as Box<dyn Feature>;
                    (kind, view, OverlayFilesSource::Commit(hash))
                }
                OverlayFilesSource::Range { from, to } => {
                    let file = list.files[next].clone();
                    let kind = OverlayKind::RangeFile {
                        from: from.clone(),
                        to: to.clone(),
                        path: file.path.clone(),
                    };
                    let view = Box::new(DiffTool::readonly(
                        repo,
                        file,
                        git::DiffSource::Range(from.clone(), to.clone()),
                        &self.ctx,
                    )) as Box<dyn Feature>;
                    (kind, view, OverlayFilesSource::Range { from, to })
                }
            };
            if let Some(tab) = self.view.diff_tabs.get_mut(tab_idx) {
                tab.kind = kind;
                tab.view = view;
                tab.files = Some(OverlayFileList {
                    files: list.files,
                    index: next,
                    source: new_source,
                });
            }
            return;
        }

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

    fn draw_file_nav_bar(&self, ui: &mut egui::Ui, list: &OverlayFileList) -> Option<isize> {
        if list.files.len() <= 1 {
            return None;
        }
        let mut step = None;
        let prev_b = self.settings.binding(crate::settings_db::ShortcutAction::DiffPrevFile);
        let next_b = self.settings.binding(crate::settings_db::ShortcutAction::DiffNextFile);
        if ui.ctx().input_mut(|i| i.consume_key(prev_b.modifiers, prev_b.key)) {
            step = Some(-1);
        } else if ui.ctx().input_mut(|i| i.consume_key(next_b.modifiers, next_b.key)) {
            step = Some(1);
        }

        let p = Palette::of(ui);
        egui::Frame::new()
            .fill(p.panel_bg)
            .inner_margin(egui::Margin::symmetric(12, 4))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let has_prev = list.index > 0;
                    let has_next = list.index + 1 < list.files.len();
                    widgets::ghost(ui);
                    let prev = ui.add_enabled_ui(has_prev, |ui| {
                        widgets::arrow_button(ui, "Prev file", widgets::Icon::ArrowLeft, true)
                    });
                    if prev
                        .inner
                        .on_hover_text(format!("Previous file ({})", prev_b.format()))
                        .clicked()
                    {
                        step = Some(-1);
                    }
                    let next = ui.add_enabled_ui(has_next, |ui| {
                        widgets::arrow_button(ui, "Next file", widgets::Icon::ArrowRight, false)
                    });
                    if next
                        .inner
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
        step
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

        let step = self
            .view
            .overlay_files
            .as_ref()
            .and_then(|list| self.draw_file_nav_bar(ui, list));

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

    /// Draw the active diff tab and act on what it reports.
    pub(crate) fn diff_tab_ui(&mut self, ui: &mut egui::Ui) {
        let Some(tab_idx) = self.view.active_diff_tab else {
            return;
        };
        if tab_idx >= self.view.diff_tabs.len() {
            self.view.active_diff_tab = None;
            return;
        }

        if let Some(split) = ui.ctx().data(|d| d.get_temp::<bool>(egui::Id::unique("diff-split")))
            && split != self.settings.diff_side_by_side
        {
            self.settings.set_diff_side_by_side(split);
        }

        let step = self
            .view
            .diff_tabs
            .get(tab_idx)
            .and_then(|t| t.files.as_ref())
            .and_then(|list| self.draw_file_nav_bar(ui, list));

        let Some(tab) = self.view.diff_tabs.get_mut(tab_idx) else {
            return;
        };
        let event = tab.view.show(ui);
        if tab.preview && tab.view.has_unsaved_work() {
            tab.preview = false;
        }

        match event {
            FeatureEvent::None => {}
            FeatureEvent::Close => {
                self.close_diff_tab(tab_idx);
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
        let mut select_diff: Option<usize> = None;
        let mut pin_diff: Option<usize> = None;
        let mut close_diff: Option<usize> = None;
        let mut close_others: Option<usize> = None;
        let mut close_all_diffs = false;
        let mut file_action: Option<(usize, u8)> = None;
        let page_active = self.view.active_diff_tab.is_none() && self.view.overlay.is_none();
        let scroll_to_active = self.view.scroll_to_active_diff_tab;
        self.view.scroll_to_active_diff_tab = false;

        let strip_rect = egui::Rect::from_min_size(
            ui.cursor().min,
            egui::vec2(ui.available_width(), 30.0),
        );
        ui.scope(|ui| {
            ui.spacing_mut().scroll = widgets::tab_scroll_style();
            egui::ScrollArea::horizontal()
                .id_salt("page-diff-tabs-scroll")
                .show(ui, |ui| {
                    // Convert vertical mouse wheel to horizontal scrolling when hovering the tab strip.
                    if ui.rect_contains_pointer(strip_rect) {
                        let dy = ui.input(|i| i.smooth_scroll_delta.y);
                        if dy.abs() > 0.0 {
                            ui.scroll_with_delta(egui::vec2(dy, 0.0));
                        }
                    }
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 2.0;
                    for (page, label, count) in [
                        (Page::Graph, "History", 0),
                        (Page::Commits, "Commits", 0),
                        (Page::Branches, "Branches", 0),
                        (Page::Compare, "Compare", 0),
                        (Page::Stashes, "Stashes", stashes),
                        (Page::Worktrees, "Worktrees", 0),
                        (Page::Submodules, "Submodules", submodules),
                        (Page::Remotes, "Remotes", 0),
                        (Page::Files, "Files", 0),
                    ] {
                        if widgets::tab(ui, label, count, page_active && self.page == page)
                            .clicked()
                        {
                            target = Some(page);
                        }
                    }
                    if self.view.azure_repo.is_some() {
                        let pr_count = self
                            .view
                            .azure_overview
                            .items()
                            .map_or(0, |o| o.pull_requests.len());
                        if widgets::tab(
                            ui,
                            "Azure DevOps",
                            pr_count,
                            page_active && self.page == Page::Azure,
                        )
                        .clicked()
                        {
                            target = Some(Page::Azure);
                        }
                    }
                    if self.view.github_repo.is_some() {
                        let pr_count = self
                            .view
                            .github_overview
                            .items()
                            .map_or(0, |o| o.open_prs.len());
                        if widgets::tab(
                            ui,
                            "GitHub",
                            pr_count,
                            page_active && self.page == Page::GitHub,
                        )
                        .clicked()
                        {
                            target = Some(Page::GitHub);
                        }
                    }

                    if !self.view.diff_tabs.is_empty() {
                        ui.add_space(Space::XS);
                        let sep_rect =
                            ui.allocate_exact_size(egui::vec2(1.0, 18.0), egui::Sense::hover()).0;
                        ui.painter().vline(
                            sep_rect.center().x,
                            sep_rect.y_range(),
                            Stroke::new(1.0, p.border),
                        );
                        ui.add_space(Space::XS);

                        for (idx, tab) in self.view.diff_tabs.iter().enumerate() {
                            let selected = self.view.overlay.is_none()
                                && self.view.active_diff_tab == Some(idx);
                            let (resp, x_clicked) =
                                widgets::diff_tab(ui, tab.title(), selected, tab.preview);
                            if selected && scroll_to_active {
                                resp.scroll_to_me(None);
                            }
                            let resp = resp.on_hover_text(tab.tooltip());
                            if x_clicked || resp.middle_clicked() {
                                close_diff = Some(idx);
                            } else if resp.double_clicked() {
                                pin_diff = Some(idx);
                                select_diff = Some(idx);
                            } else if resp.clicked() {
                                select_diff = Some(idx);
                            }
                            let is_preview = tab.preview;
                            let has_file = tab.file_target().is_some();
                            resp.context_menu(|ui| {
                                if is_preview && ui.button("Keep open").clicked() {
                                    pin_diff = Some(idx);
                                    ui.close();
                                }
                                if ui.button("Close").clicked() {
                                    close_diff = Some(idx);
                                    ui.close();
                                }
                                if self.view.diff_tabs.len() > 1
                                    && ui.button("Close others").clicked()
                                {
                                    close_others = Some(idx);
                                    ui.close();
                                }
                                if ui.button("Close all diffs").clicked() {
                                    close_all_diffs = true;
                                    ui.close();
                                }
                                if has_file {
                                    ui.separator();
                                    if ui.button("Copy path").clicked() {
                                        file_action = Some((idx, 0));
                                        ui.close();
                                    }
                                    if ui.button("Open in Remote").clicked() {
                                        file_action = Some((idx, 1));
                                        ui.close();
                                    }
                                    if ui.button("Reveal in File Explorer").clicked() {
                                        file_action = Some((idx, 2));
                                        ui.close();
                                    }
                                }
                            });
                        }
                    }
                    });
                });
        });
        let y = ui.min_rect().bottom();
        ui.painter().hline(ui.max_rect().x_range(), y, Stroke::new(1.0, p.border));
        if let Some((idx, what)) = file_action
            && let Some(repo) = self.selected().cloned()
            && let Some((path, rev)) =
                self.view.diff_tabs.get(idx).and_then(|t| t.file_target()).map(|(p, r)| (p.to_string(), r.map(str::to_string)))
        {
            match what {
                0 => {
                    ui.ctx().copy_text(path);
                    self.toasts.push(ToastKind::Success, "Path copied", "");
                }
                1 => match crate::ui::features::remote_file_url(&repo, &path, rev.as_deref(), None, ui.ctx()) {
                    Some(url) => {
                        if let Err(e) = crate::azure::open_in_browser(&url) {
                            self.toasts.push(ToastKind::Error, "Could not open the browser", &e);
                        }
                    }
                    None => self.toasts.push(
                        ToastKind::Error,
                        "No supported remote",
                        "No supported remote configured for this repository",
                    ),
                },
                _ => self.jobs.reveal_in_explorer(repo.join(path)),
            }
        }
        if let Some(idx) = pin_diff
            && let Some(tab) = self.view.diff_tabs.get_mut(idx)
        {
            tab.preview = false;
        }
        if let Some(idx) = select_diff {
            self.leaving(move |app| {
                app.view.overlay = None;
                app.view.overlay_files = None;
                if idx < app.view.diff_tabs.len() {
                    app.view.active_diff_tab = Some(idx);
                    app.view.scroll_to_active_diff_tab = true;
                }
            });
        }
        if let Some(idx) = close_diff {
            self.close_diff_tab(idx);
        } else if let Some(idx) = close_others {
            self.close_other_diff_tabs(idx);
        } else if close_all_diffs {
            self.close_all_diff_tabs();
        }
        if let Some(page) = target {
            self.go(page);
        }
    }
}
