//! Modal confirmations and input dialogs.
use crate::ui::widgets::Pointer as _;
use crate::theme::{Space, TextSize};
use crate::app::App;
use crate::azure::{
    AzureRepo,
    api::{AzureProjectRepo, CreatePrRequest},
};
use crate::github::{
    GitHubRepo,
    api::{GhCreatePrRequest, GhRepoInfo},
};
use crate::git::{
    self, CommitOptions, GitResult, MergeMode, MergeOptions, MergePreview, PurgeProgress, Remote,
    StashOptions, WorktreeTarget,
};
use crate::model::{ChangeKind, FileChange, ResetMode};
use crate::theme::Palette;
use crate::ui::fonts::semibold;
use crate::ui::jobs::{Data, Op, Then, short};
use crate::ui::toasts::ToastKind;
use crate::ui::worktrees::suggested_path;
use egui::{Key, RichText, vec2};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// A branch offered for deletion by "Clean up".
pub struct Cleanup {
    pub name: String,
    pub merged: bool,
    pub gone: bool,
    pub checked: bool,
}

#[derive(Clone, Copy, PartialEq)]
pub enum TreeMode {
    Branch,
    NewBranch,
    Detached,
}

pub struct WorktreeRemoveTarget {
    pub path: PathBuf,
    pub dirty: usize,
    pub locked: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeleteGroupAction {
    Ungroup,
    MoveToGroup,
    RemoveRepos,
}

pub enum Dialog {
    AdvancedCommit {
        repo: PathBuf,
        message: String,
        author_name: String,
        author_email: String,
        author_date: String,
        committer_same_as_author: bool,
        committer_name: String,
        committer_email: String,
        committer_date: String,
        amend: bool,
        stage_all: bool,
        staged_count: usize,
        unstaged_count: usize,
        signoff: bool,
        allow_empty: bool,
        no_verify: bool,
        gpg_sign: bool,
        signing_configured: bool,
        can_push: bool,
        then: Then,
    },
    /// Yes/no question in front of one operation.
    Confirm {
        repo: PathBuf,
        title: &'static str,
        text: String,
        /// Highlighted consequence; also turns the confirm button red.
        warning: Option<&'static str>,
        action: &'static str,
        op: Op,
    },
    Discard { repo: PathBuf, changes: Vec<FileChange> },
    PurgeAndIgnore { repo: PathBuf, patterns: Vec<String> },
    PurgeProgress {
        patterns: Vec<String>,
        progress: Arc<Mutex<PurgeProgress>>,
        cancel: Arc<AtomicBool>,
    },
    DeleteBranch { repo: PathBuf, name: String, force: bool },
    NewBranch { repo: PathBuf, start: String, name: String, switch: bool },
    RenameBranch { repo: PathBuf, old: String, name: String },
    NewTag { repo: PathBuf, hash: String, name: String, message: String },
    /// Checkout with uncommitted changes around.
    Checkout { repo: PathBuf, target: String, carry: bool },
    Merge {
        repo: PathBuf,
        rev: String,
        options: MergeOptions,
        message: String,
        /// Matches the preview request.
        generation: u64,
        preview: Option<GitResult<MergePreview>>,
    },
    Cleanup { repo: PathBuf, items: Vec<Cleanup> },
    BulkDeleteBranches {
        repo: PathBuf,
        /// (branch_name, merged)
        local: Vec<(String, bool)>,
        remote: Vec<String>,
        force: bool,
    },
    StashSave {
        repo: PathBuf,
        message: String,
        untracked: bool,
        keep_index: bool,
        files: Vec<(FileChange, bool)>,
    },
    StashBranch { repo: PathBuf, index: usize, hash: String, name: String },
    StashRename { repo: PathBuf, index: usize, hash: String, old: String, message: String },
    WorktreeAdd {
        repo: PathBuf,
        /// Main working tree, for the suggested folder.
        main: PathBuf,
        mode: TreeMode,
        branch: String,
        name: String,
        start: String,
        path: String,
        path_edited: bool,
    },
    WorktreeRemove { repo: PathBuf, path: PathBuf, dirty: usize, locked: bool, force: bool },
    BulkRemoveWorktrees { repo: PathBuf, targets: Vec<WorktreeRemoveTarget>, force: bool },
    WorktreeLock { repo: PathBuf, path: PathBuf, reason: String },
    Remote { repo: PathBuf, existing: Option<Remote>, name: String, url: String },
    SubmoduleAdd { repo: PathBuf, url: String, path: String, path_edited: bool, branch: String },
    SubmoduleEdit {
        repo: PathBuf,
        path: String,
        old_url: String,
        url: String,
        old_branch: String,
        branch: String,
        sync: bool,
    },
    Clone {
        url: String,
        parent: String,
        name: String,
        name_edited: bool,
        recurse_submodules: bool,
        azure_org: String,
        azure_filter: String,
        azure_loading: bool,
        azure_repos: Option<GitResult<Vec<AzureProjectRepo>>>,
        github_host: String,
        github_owner: String,
        github_filter: String,
        github_loading: bool,
        github_repos: Option<GitResult<Vec<GhRepoInfo>>>,
    },
    CreatePullRequest {
        az: AzureRepo,
        source: String,
        target: String,
        title: String,
        description: String,
        is_draft: bool,
        work_items: String,
    },
    CreateGitHubPr {
        gh: GitHubRepo,
        source: String,
        target: String,
        title: String,
        description: String,
        is_draft: bool,
    },
    Init { path: String },
    NewRepoGroup { parent_id: Option<String>, name: String, repos_to_assign: Vec<PathBuf> },
    RenameRepoGroup { id: String, old_name: String, name: String },
    DeleteRepoGroup {
        id: String,
        name: String,
        repo_count: usize,
        subgroup_count: usize,
        action: DeleteGroupAction,
        target_group_id: Option<String>,
    },
    /// The open view has unsaved work; the closure is what the user wanted to do.
    Leave(Box<dyn FnOnce(&mut App)>),
}

impl Dialog {
    pub fn confirm(repo: PathBuf, op: Op) -> Self {
        let mut warning = None;
        let (title, text, action) = match &op {
            Op::Rebase(r) => {
                warning = Some("Rebasing rewrites the commits of the current branch.");
                ("Rebase", format!("Rebase the current branch onto {}?", short(r)), "Rebase")
            }
            Op::CherryPick(h) => (
                "Cherry-pick",
                format!("Apply commit {} on top of the current branch?", short(h)),
                "Cherry-pick",
            ),
            Op::Revert(h) => {
                ("Revert", format!("Create a new commit that undoes {}?", short(h)), "Revert")
            }
            Op::Reset(h, mode) => {
                let (title, effect) = match mode {
                    ResetMode::Soft => ("Soft reset", "Later changes stay staged."),
                    ResetMode::Mixed => {
                        ("Mixed reset", "Later changes stay in the working tree, unstaged.")
                    }
                    ResetMode::Hard => {
                        warning = Some(
                            "HARD reset: all uncommitted changes are permanently destroyed and \
                             commits after this point leave the branch. This cannot be undone \
                             for uncommitted work.",
                        );
                        ("Hard reset", "The index and working tree are overwritten.")
                    }
                };
                (title, format!("Move the current branch to {}. {effect}", short(h)), "Reset")
            }
            Op::Stage(_) => (
                "Mark as resolved",
                "Stage the conflicted files?".to_owned(),
                "Stage",
            ),
            Op::UndoCommit => (
                "Undo last commit",
                "Remove the last commit from the branch? Its changes stay staged and its \
                 message returns to the commit box."
                    .to_owned(),
                "Undo commit",
            ),
            Op::ForcePush => {
                warning = Some(
                    "Commits on the server that are not in your branch disappear from it. The \
                     push is refused if somebody pushed since your last fetch.",
                );
                (
                    "Force push (with lease)",
                    "Overwrite the upstream branch with your local one?".to_owned(),
                    "Force push",
                )
            }
            Op::PushTags(remote) => {
                ("Push tags", format!("Push all local tags to {remote}?"), "Push tags")
            }
            Op::DeleteRemoteBranch(name) => {
                warning = Some(
                    "This deletes the branch ON THE SERVER, for everyone who uses this remote.",
                );
                ("Delete remote branch", format!("Delete {name}?"), "Delete on remote")
            }
            Op::DeleteTag(name) => {
                ("Delete tag", format!("Delete the local tag {name}?"), "Delete")
            }
            Op::StashDrop { index, .. } => {
                warning = Some("The stashed changes are thrown away.");
                ("Drop stash", format!("Drop stash@{{{index}}}?"), "Drop")
            }
            Op::RemoteRemove(name) => {
                warning = Some("Its remote-tracking branches disappear from this repository.");
                ("Remove remote", format!("Remove the remote {name}?"), "Remove")
            }
            Op::SubmoduleDeinit { path, force } => {
                if *force {
                    warning = Some("Uncommitted changes inside the submodule will be discarded.");
                }
                ("Deinit submodule", format!("Deinitialize submodule {path}?"), "Deinit")
            }
            Op::SubmoduleRemove(path) => {
                warning = Some(
                    "Removes the submodule from .gitmodules, the index, working tree, and .git/modules.",
                );
                ("Remove submodule", format!("Remove submodule {path}?"), "Remove")
            }
            Op::WorktreePrune => (
                "Prune worktrees",
                "Forget all worktrees whose folders no longer exist?".to_owned(),
                "Prune",
            ),
            Op::Skip => {
                warning = Some("The changes of the current commit are left out.");
                ("Skip commit", "Skip this commit and continue?".to_owned(), "Skip")
            }
            Op::Abort => {
                warning = Some("Conflict resolutions made so far are thrown away.");
                (
                    "Abort operation",
                    "Abort and return to the state before it started?".to_owned(),
                    "Abort",
                )
            }
            Op::ResetConflicts => {
                warning = Some(
                    "The conflicted files return to HEAD and staged changes are discarded. \
                     Unrelated unstaged changes are kept.",
                );
                (
                    "Reset conflicted state",
                    "Give up on resolving these conflicts?".to_owned(),
                    "Reset",
                )
            }
            other => (other.label(), format!("{}?", other.label()), "Continue"),
        };
        Dialog::Confirm { repo, title, text, warning, action, op }
    }

    /// Replace the question of a confirmation with a more specific one.
    pub fn set_text(&mut self, new: String) {
        if let Dialog::Confirm { text, .. } = self {
            *text = new;
        }
    }

    pub fn set_preview(&mut self, id: u64, result: GitResult<MergePreview>) {
        if let Dialog::Merge { generation, preview, .. } = self
            && *generation == id
        {
            *preview = Some(result);
        }
    }

    /// A folder chosen with the native picker.
    pub fn set_folder(&mut self, folder: &Path) {
        let text = folder.display().to_string();
        match self {
            Dialog::Clone { parent, .. } => *parent = text,
            Dialog::Init { path } => *path = text,
            Dialog::WorktreeAdd { path, path_edited, .. } => {
                *path = text;
                *path_edited = true;
            }
            _ => {}
        }
    }

    /// (title, confirm button, destructive).
    fn heading(&self) -> (&'static str, &'static str, bool) {
        match self {
            Dialog::AdvancedCommit { amend, then, .. } => (
                if *amend { "Advanced Amend Commit" } else { "Advanced Commit" },
                match then {
                    Then::Nothing if *amend => "Amend",
                    Then::Nothing => "Commit",
                    Then::Push => "Commit & Push",
                    Then::Sync => "Commit & Sync",
                },
                false,
            ),
            Dialog::Confirm { title, action, warning, .. } => (title, action, warning.is_some()),
            Dialog::Discard { changes, .. } => (
                "Discard changes?",
                if changes.len() == 1 { "Discard" } else { "Discard all" },
                true,
            ),
            Dialog::PurgeAndIgnore { patterns, .. } => (
                "Delete from Git, disk & history?",
                if patterns.len() == 1 { "Delete & ignore" } else { "Delete all & ignore" },
                true,
            ),
            Dialog::PurgeProgress { .. } => ("Purging from Git & history…", "Cancel", true),
            Dialog::DeleteBranch { force, .. } => ("Delete branch", "Delete", *force),
            Dialog::NewBranch { switch: true, .. } => {
                ("Create branch", "Create and checkout", false)
            }
            Dialog::NewBranch { .. } => ("Create branch", "Create", false),
            Dialog::RenameBranch { .. } => ("Rename branch", "Rename", false),
            Dialog::NewTag { .. } => ("Create tag", "Create tag", false),
            Dialog::Checkout { .. } => ("Uncommitted changes", "Checkout", false),
            Dialog::Merge { .. } => ("Merge", "Merge", false),
            Dialog::Cleanup { .. } => ("Clean up branches", "Delete selected", true),
            Dialog::BulkDeleteBranches { local, remote, .. } => match (local.is_empty(), remote.is_empty()) {
                (false, true) => ("Delete selected branches", "Delete local", true),
                (true, false) => ("Delete remote branches", "Delete remote", true),
                _ => ("Delete local and remote branches", "Delete local & remote", true),
            },
            Dialog::StashSave { .. } => ("Stash changes", "Stash", false),
            Dialog::StashBranch { .. } => ("Branch from stash", "Create branch", false),
            Dialog::StashRename { .. } => ("Rename stash", "Rename", false),
            Dialog::WorktreeAdd { .. } => ("Add worktree", "Add worktree", false),
            Dialog::WorktreeRemove { .. } => ("Remove worktree", "Remove", true),
            Dialog::BulkRemoveWorktrees { .. } => ("Remove selected worktrees", "Remove all", true),
            Dialog::WorktreeLock { .. } => ("Lock worktree", "Lock", false),
            Dialog::Remote { existing: None, .. } => ("Add remote", "Add", false),
            Dialog::Remote { .. } => ("Edit remote", "Save", false),
            Dialog::SubmoduleAdd { .. } => ("Add submodule", "Add", false),
            Dialog::SubmoduleEdit { .. } => ("Edit submodule", "Save", false),
            Dialog::Clone { .. } => ("Clone repository", "Clone", false),
            Dialog::CreatePullRequest { .. } => ("Create Pull Request", "Create PR", false),
            Dialog::CreateGitHubPr { .. } => ("Create GitHub Pull Request", "Create PR", false),
            Dialog::Init { .. } => ("New repository", "Initialize", false),
            Dialog::NewRepoGroup { parent_id: Some(_), .. } => ("New subgroup", "Create", false),
            Dialog::NewRepoGroup { parent_id: None, .. } => ("New group", "Create", false),
            Dialog::RenameRepoGroup { .. } => ("Rename group", "Rename", false),
            Dialog::DeleteRepoGroup { .. } => ("Delete group", "Delete", true),
            Dialog::Leave(_) => ("Discard unsaved work?", "Discard", true),
        }
    }
}

/// Cheap client-side check; git has the final word.
pub fn valid_ref_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with(['-', '/', '.'])
        && !name.ends_with(['/', '.'])
        && !name.ends_with(".lock")
        && !name.contains("..")
        && !name.contains("@{")
        && !name.chars().any(|c| c.is_control() || " ~^:?*[\\".contains(c))
}

/// "https://host/group/app.git" -> "app".
fn clone_name(url: &str) -> String {
    let url = url.trim().trim_end_matches(['/', '\\']);
    let url = url.strip_suffix(".git").unwrap_or(url).trim_end_matches(['/', '\\']);
    url.rsplit(['/', '\\', ':']).next().unwrap_or("").to_owned()
}

/// Single-line input that grabs focus when the dialog opens.
fn text_input(ui: &mut egui::Ui, value: &mut String, hint: &'static str) -> egui::Response {
    let edit = ui.add(
        egui::TextEdit::singleline(value)
            .hint_text(hint)
            .desired_width(f32::INFINITY)
            .margin(egui::Margin::symmetric(8, 5)),
    );
    if ui.memory(|m| m.focused().is_none()) {
        edit.request_focus();
    }
    edit
}

/// [`text_input`] for ref names. Returns validity.
fn name_input(ui: &mut egui::Ui, name: &mut String, hint: &'static str) -> bool {
    text_input(ui, name, hint);
    let valid = valid_ref_name(name);
    if !name.is_empty() && !valid {
        ui.colored_label(Palette::of(ui).deleted, "Not a valid name");
    }
    valid
}

/// Path field with a "Browse" button. Returns (edited, browse requested).
fn folder_input(ui: &mut egui::Ui, value: &mut String, hint: &'static str) -> (bool, bool) {
    let mut result = (false, false);
    ui.horizontal(|ui| {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            result.1 = ui.button("Browse…").clicked();
            result.0 = text_input(ui, value, hint).changed();
        });
    });
    result
}

fn note(ui: &mut egui::Ui, text: impl Into<String>, color: egui::Color32) {
    ui.add(egui::Label::new(RichText::new(text.into()).color(color)).wrap());
}

/// What choosing `mode` does to the current branch, in plain words.
fn merge_mode_help(mode: MergeMode) -> &'static str {
    match mode {
        MergeMode::Default => {
            "If your branch has no commits of its own, it just moves forward to the merged \
             one (no new commit). Otherwise a merge commit joins the two histories."
        }
        MergeMode::NoFastForward => {
            "A merge commit is created even when moving forward would be enough, so the \
             history keeps showing that a branch was merged here."
        }
        MergeMode::FastForwardOnly => {
            "Your branch only moves forward. If both branches have their own commits, \
             nothing is merged."
        }
        MergeMode::Squash => {
            "All incoming changes are staged as one set and you commit them yourself. The \
             original commits and the link to the merged branch are not kept in history."
        }
    }
}

fn field(ui: &mut egui::Ui, label: &str) {
    let p = Palette::of(ui);
    ui.add_space(Space::XS);
    ui.label(RichText::new(label).small().color(p.text_dim));
}

fn ref_combo(
    ui: &mut egui::Ui,
    salt: &str,
    value: &mut String,
    head: bool,
    branches: &[crate::model::Branch],
) {
    let mut items = Vec::with_capacity(branches.len() + usize::from(head));
    if head {
        items.push(crate::ui::widgets::PickerItem {
            value: Some("HEAD"),
            label: "HEAD".into(),
        });
    }
    for b in branches {
        items.push(crate::ui::widgets::PickerItem {
            value: Some(b.name.as_str()),
            label: b.name.as_str().into(),
        });
    }
    let width = (ui.available_width() - 8.0).max(120.0);
    crate::ui::widgets::searchable_ref_picker(
        ui,
        salt,
        width,
        value,
        "Choose…",
        "Type to filter branches…",
        &items,
    );
}

fn preview_box(ui: &mut egui::Ui, preview: &Option<GitResult<MergePreview>>, mode: MergeMode) {
    let p = Palette::of(ui);
    egui::Frame::new()
        .fill(p.panel_bg)
        .stroke(egui::Stroke::new(1.0, p.border))
        .corner_radius(8)
        .inner_margin(10)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            match preview {
                None => {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.colored_label(p.text_dim, "Checking for conflicts…");
                    });
                }
                Some(Err(e)) => note(ui, format!("No preview available: {e}"), p.text_dim),
                Some(Ok(m)) if m.up_to_date => note(ui, "Already up to date.", p.text_dim),
                Some(Ok(m)) => {
                    let files = format!("{} file(s) change", m.files.len());
                    if mode == MergeMode::FastForwardOnly && !m.can_fast_forward {
                        note(ui, "Fast-forward is not possible: the branches diverged.", p.deleted);
                    } else if m.conflicts.is_empty() {
                        let how =
                            if m.can_fast_forward { "can fast-forward" } else { "no conflicts" };
                        note(ui, format!("{files}  ·  {how}"), p.added);
                    } else {
                        let n = m.conflicts.len();
                        note(ui, format!("{files}  ·  {n} conflict(s) expected"), p.conflict);
                        egui::ScrollArea::vertical().max_height(120.0).show(ui, |ui| {
                            for c in &m.conflicts {
                                let kind = c.kind.trim_start_matches("CONFLICT ");
                                let line = format!("{}   {kind}", c.path);
                                ui.add(egui::Label::new(line).truncate())
                                    .on_hover_text(&c.message);
                            }
                        });
                    }
                }
            }
        });
}

impl App {
    /// Switch branches; asks what to do with uncommitted changes first.
    pub(crate) fn request_checkout(&mut self, target: String) {
        let Some(repo) = self.selected().cloned() else {
            return;
        };
        if self.selected_status().is_some_and(|s| s.change_count() > 0) {
            self.dialog = Some(Dialog::Checkout { repo, target, carry: true });
        } else {
            self.run_op(repo, Op::Checkout(target));
        }
    }

    /// Merge dialog with a preview of the result.
    pub(crate) fn request_merge(&mut self, rev: String) {
        let Some(repo) = self.selected().cloned() else {
            return;
        };
        let generation = self.id();
        let (path, target) = (repo.clone(), rev.clone());
        self.jobs
            .load(generation, move || Data::MergePreview(git::preview_merge(&path, &target)));
        self.dialog = Some(Dialog::Merge {
            repo,
            rev,
            options: MergeOptions::default(),
            message: String::new(),
            generation,
            preview: None,
        });
    }

    pub(crate) fn dialog_ui(&mut self, ctx: &egui::Context) {
        let Some(mut dialog) = self.dialog.take() else {
            return;
        };
        let mut confirmed = false;
        let mut cancelled = false;
        let mut browse = false;
        let mut load_az_org: Option<String> = None;
        let mut open_az_browser: Option<String> = None;
        let mut load_gh_repos: Option<(String, String)> = None;
        let mut open_gh_browser: Option<String> = None;
        let dirty = self.selected_status().is_some_and(|s| s.change_count() > 0);
        let current = self.selected_status().map(|s| s.branch.clone()).unwrap_or_default();
        let branches = &self.view.branches;

        let modal = egui::Modal::new(egui::Id::unique("dialog"))
            .frame(crate::theme::modal_frame(ctx))
            .show(ctx, |ui| {
            ui.set_width(if matches!(dialog, Dialog::AdvancedCommit { .. }) { 490.0 } else { 450.0 });
            let p = Palette::of(ui);
            let (title, action, danger) = dialog.heading();
            ui.label(RichText::new(title).font(semibold(TextSize::LG)));
            ui.add_space(Space::SM);

            let mut can_confirm = true;
            // Dialogs with a text field confirm on Enter.
            let mut enter_confirms = false;
            match &mut dialog {
                Dialog::AdvancedCommit {
                    message,
                    author_name,
                    author_email,
                    author_date,
                    committer_same_as_author,
                    committer_name,
                    committer_email,
                    committer_date,
                    amend,
                    stage_all,
                    staged_count,
                    unstaged_count,
                    signoff,
                    allow_empty,
                    no_verify,
                    gpg_sign,
                    can_push,
                    then,
                    ..
                } => {
                    field(ui, "Commit message");
                    let msg_hint = if *amend {
                        "Commit message (empty keeps existing message)"
                    } else {
                        "Commit message"
                    };
                    let msg_edit = ui.add(
                        egui::TextEdit::multiline(message)
                            .hint_text(msg_hint)
                            .desired_rows(4)
                            .desired_width(f32::INFINITY)
                            .margin(egui::Margin::symmetric(8, 6)),
                    );
                    if ui.memory(|m| m.focused().is_none()) {
                        msg_edit.request_focus();
                    }

                    field(ui, "Author");
                    ui.columns(2, |cols| {
                        cols[0].add(
                            egui::TextEdit::singleline(author_name)
                                .hint_text("Author name")
                                .desired_width(f32::INFINITY)
                                .margin(egui::Margin::symmetric(8, 5)),
                        );
                        cols[1].add(
                            egui::TextEdit::singleline(author_email)
                                .hint_text("Author email")
                                .desired_width(f32::INFINITY)
                                .margin(egui::Margin::symmetric(8, 5)),
                        );
                    });

                    field(ui, "Author date & time (YYYY-MM-DD HH:MM:SS +HHMM)");
                    ui.horizontal(|ui| {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.button("Now").on_hover_text("Reset to current local date & time").clicked() {
                                *author_date = git::current_local_datetime_iso();
                            }
                            ui.add(
                                egui::TextEdit::singleline(author_date)
                                    .hint_text("YYYY-MM-DD HH:MM:SS +HHMM")
                                    .desired_width(f32::INFINITY)
                                    .margin(egui::Margin::symmetric(8, 5)),
                            );
                        });
                    });

                    ui.add_space(Space::XS);
                    ui.checkbox(
                        committer_same_as_author,
                        "Same committer identity & date as author",
                    )
                    .pointer();
                    if !*committer_same_as_author {
                        field(ui, "Committer");
                        ui.columns(2, |cols| {
                            cols[0].add(
                                egui::TextEdit::singleline(committer_name)
                                    .hint_text("Committer name")
                                    .desired_width(f32::INFINITY)
                                    .margin(egui::Margin::symmetric(8, 5)),
                            );
                            cols[1].add(
                                egui::TextEdit::singleline(committer_email)
                                    .hint_text("Committer email")
                                    .desired_width(f32::INFINITY)
                                    .margin(egui::Margin::symmetric(8, 5)),
                            );
                        });
                        field(ui, "Committer date & time");
                        ui.horizontal(|ui| {
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if ui.button("Now").clicked() {
                                    *committer_date = git::current_local_datetime_iso();
                                }
                                ui.add(
                                    egui::TextEdit::singleline(committer_date)
                                        .hint_text("YYYY-MM-DD HH:MM:SS +HHMM")
                                        .desired_width(f32::INFINITY)
                                        .margin(egui::Margin::symmetric(8, 5)),
                                );
                            });
                        });
                    }

                    field(ui, "Options");
                    ui.columns(2, |cols| {
                        cols[0].add_enabled(
                            *unstaged_count > 0,
                            egui::Checkbox::new(
                                stage_all,
                                format!("Stage all unstaged ({unstaged_count})"),
                            ),
                        ).pointer();
                        cols[0].checkbox(amend, "Amend last commit").pointer();
                        cols[0].checkbox(signoff, "Sign-off (--signoff)").pointer();
                        cols[1].checkbox(allow_empty, "Allow empty (--allow-empty)").pointer();
                        cols[1].checkbox(no_verify, "Skip hooks (--no-verify)").pointer();
                        cols[1].checkbox(gpg_sign, "Sign commit (-S)").pointer();
                    });

                    field(ui, "After commit");
                    ui.horizontal(|ui| {
                        ui.selectable_value(then, Then::Nothing, "Commit only");
                        ui.add_enabled_ui(*can_push, |ui| {
                            ui.selectable_value(then, Then::Push, "Commit & Push");
                            ui.selectable_value(then, Then::Sync, "Commit & Sync");
                        });
                    });

                    let has_changes =
                        *staged_count > 0 || (*stage_all && *unstaged_count > 0) || *amend || *allow_empty;
                    can_confirm = (!message.trim().is_empty() || *amend) && has_changes;
                }
                Dialog::Confirm { text, warning, .. } => {
                    ui.add(egui::Label::new(text.as_str()).wrap());
                    if let Some(warning) = warning {
                        ui.add_space(Space::XS);
                        note(ui, *warning, p.deleted);
                    }
                }
                Dialog::Discard { changes, .. } => {
                    ui.add(
                        egui::Label::new(
                            "This permanently throws away the working tree changes below. \
                             Untracked files are deleted. This cannot be undone.",
                        )
                        .wrap(),
                    );
                    ui.add_space(Space::SM);
                    egui::ScrollArea::vertical().max_height(180.0).show_rows(
                        ui,
                        18.0,
                        changes.len(),
                        |ui, range| {
                            for c in &changes[range] {
                                let line = format!("{}   {}", c.kind.letter(), c.path);
                                ui.add(
                                    egui::Label::new(RichText::new(line).color(p.text_dim))
                                        .truncate(),
                                );
                            }
                        },
                    );
                }
                Dialog::PurgeAndIgnore { patterns, .. } => {
                    ui.add(
                        egui::Label::new(
                            "This permanently deletes the selected item(s) from disk, removes them \
                             from the Git index and all commits/tags in history, and adds them to \
                             .gitignore.",
                        )
                        .wrap(),
                    );
                    ui.add_space(Space::XS);
                    note(
                        ui,
                        "Rewrites Git history across all branches and tags. Cannot be undone, and \
                         requires a force-push if already pushed.",
                        p.deleted,
                    );
                    ui.add_space(Space::SM);
                    egui::ScrollArea::vertical().max_height(180.0).show_rows(
                        ui,
                        18.0,
                        patterns.len(),
                        |ui, range| {
                            for pat in &patterns[range] {
                                ui.add(
                                    egui::Label::new(RichText::new(pat).color(p.text_dim))
                                        .truncate(),
                                );
                            }
                        },
                    );
                }
                Dialog::PurgeProgress { patterns, progress, .. } => {
                    ui.ctx().request_repaint_after(std::time::Duration::from_millis(80));
                    let snap = progress.lock().map(|g| g.clone()).unwrap_or_default();
                    let label = if snap.cancelling {
                        "Cancelling…".to_owned()
                    } else if snap.stage.is_empty() {
                        "Starting…".to_owned()
                    } else {
                        snap.stage
                    };
                    ui.add(egui::Label::new(label).wrap());
                    ui.add_space(Space::SM);
                    let bar = if snap.total > 0 {
                        let frac = (snap.current as f32 / snap.total as f32).clamp(0.0, 1.0);
                        egui::ProgressBar::new(frac).show_percentage().animate(true)
                    } else {
                        egui::ProgressBar::new(0.0).animate(true)
                    };
                    ui.add(bar);
                    if !patterns.is_empty() {
                        ui.add_space(Space::SM);
                        ui.add(
                            egui::Label::new(
                                RichText::new(patterns.join(", ")).color(p.text_dim),
                            )
                            .truncate(),
                        );
                    }
                }
                Dialog::DeleteBranch { name, force, .. } => {
                    ui.add(egui::Label::new(format!("Delete the local branch {name}?")).wrap());
                    ui.checkbox(force, "Force delete, even if it is not fully merged").pointer();
                    if *force {
                        note(ui, "Commits that exist only on this branch may be lost.", p.deleted);
                    }
                }
                Dialog::NewBranch { start, name, switch, .. } => {
                    ui.colored_label(p.text_dim, format!("Starting at {}", short(start)));
                    can_confirm = name_input(ui, name, "Branch name");
                    ui.checkbox(switch, "Switch to the new branch").pointer();
                    enter_confirms = true;
                }
                Dialog::RenameBranch { old, name, .. } => {
                    ui.colored_label(p.text_dim, format!("Renaming {old}"));
                    can_confirm = name_input(ui, name, "New branch name") && name != old;
                    enter_confirms = true;
                }
                Dialog::NewTag { hash, name, message, .. } => {
                    ui.colored_label(p.text_dim, format!("At commit {}", short(hash)));
                    can_confirm = name_input(ui, name, "Tag name");
                    ui.add(
                        egui::TextEdit::singleline(message)
                            .hint_text("Message (optional, makes an annotated tag)")
                            .desired_width(f32::INFINITY),
                    );
                    enter_confirms = true;
                }
                Dialog::Checkout { target, carry, .. } => {
                    let text =
                        format!("Switch to {} while you have uncommitted changes.", short(target));
                    note(ui, text, p.text);
                    ui.add_space(Space::XS);
                    ui.radio_value(carry, true, "Bring my changes along (stash, switch, re-apply)").pointer();
                    ui.radio_value(
                        carry,
                        false,
                        "Plain checkout (git refuses if a changed file differs)",
                    ).pointer();
                }
                Dialog::Merge { rev, options, message, preview, .. } => {
                    note(ui, format!("Merge {} into {current}", short(rev)), p.text);
                    ui.add_space(Space::SM);
                    preview_box(ui, preview, options.mode);
                    ui.add_space(Space::SM);
                    for (mode, label) in [
                        (MergeMode::Default, "Fast-forward if possible"),
                        (MergeMode::NoFastForward, "Always create a merge commit (--no-ff)"),
                        (MergeMode::FastForwardOnly, "Fast-forward only"),
                        (MergeMode::Squash, "Squash into staged changes"),
                    ] {
                        ui.radio_value(&mut options.mode, mode, label).pointer();
                    }
                    note(ui, merge_mode_help(options.mode), p.text_dim);
                    ui.add_space(Space::SM);
                    let commits =
                        !matches!(options.mode, MergeMode::Squash | MergeMode::FastForwardOnly);
                    ui.add_enabled_ui(commits, |ui| {
                        ui.checkbox(&mut options.no_commit, "Stop before committing").pointer();
                        if commits && options.no_commit {
                            let text = "The merge is prepared and staged, but you create the commit \
                                        yourself after checking the result. A fast-forward has no \
                                        commit to stop at, so it still happens right away.";
                            note(ui, text, p.text_dim);
                        }
                        ui.add(
                            egui::TextEdit::singleline(message)
                                .hint_text("Merge commit message (optional)")
                                .desired_width(f32::INFINITY),
                        );
                    });
                    if dirty {
                        let text = "You have uncommitted changes; the preview ignores them.";
                        note(ui, text, p.modified);
                    }
                    if let Some(Ok(m)) = preview {
                        can_confirm = !m.up_to_date
                            && (options.mode != MergeMode::FastForwardOnly || m.can_fast_forward);
                    }
                }
                Dialog::Cleanup { items, .. } => {
                    note(ui, "Select the local branches to delete.", p.text_dim);
                    ui.add_space(Space::XS);
                    egui::ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
                        for item in items.iter_mut() {
                            ui.horizontal(|ui| {
                                ui.checkbox(&mut item.checked, &item.name).pointer();
                                if item.merged {
                                    ui.label(RichText::new("merged").small().color(p.added));
                                }
                                if item.gone {
                                    ui.label(RichText::new("remote gone").small().color(p.deleted));
                                }
                            });
                        }
                    });
                    if items.iter().any(|i| i.checked && !i.merged) {
                        note(
                            ui,
                            "Unmerged branches are force deleted: commits only they have are lost \
                             (unless the work was squash-merged on the server).",
                            p.deleted,
                        );
                    }
                    can_confirm = items.iter().any(|i| i.checked);
                }
                Dialog::BulkDeleteBranches { local, remote, force, .. } => {
                    if !local.is_empty() {
                        note(
                            ui,
                            &format!("Local branches to delete ({}):", local.len()),
                            p.text_dim,
                        );
                        egui::ScrollArea::vertical()
                            .id_salt("bulk-del-local")
                            .max_height(140.0)
                            .show(ui, |ui| {
                                for (name, merged) in local.iter() {
                                    ui.horizontal(|ui| {
                                        ui.label(name);
                                        if *merged {
                                            ui.label(RichText::new("merged").small().color(p.added));
                                        } else {
                                            ui.label(
                                                RichText::new("unmerged").small().color(p.deleted),
                                            );
                                        }
                                    });
                                }
                            });
                        if local.iter().any(|(_, merged)| !merged) {
                            ui.add_space(Space::XS);
                            ui.checkbox(force, "Force delete unmerged branches (-D)").pointer();
                            if *force {
                                note(
                                    ui,
                                    "Unmerged branches are force deleted: commits only they have \
                                     are lost (unless the work was squash-merged on the server).",
                                    p.deleted,
                                );
                            }
                        }
                    }
                    if !remote.is_empty() {
                        if !local.is_empty() {
                            ui.add_space(Space::SM);
                        }
                        note(
                            ui,
                            &format!("Remote branches to delete ({}):", remote.len()),
                            p.text_dim,
                        );
                        egui::ScrollArea::vertical()
                            .id_salt("bulk-del-remote")
                            .max_height(140.0)
                            .show(ui, |ui| {
                                for name in remote.iter() {
                                    ui.label(name);
                                }
                            });
                        ui.add_space(Space::XS);
                        note(
                            ui,
                            "This deletes the remote branch(es) ON THE SERVER, for everyone who \
                             uses this remote.",
                            p.deleted,
                        );
                    }
                    can_confirm = !local.is_empty() || !remote.is_empty();
                }
                Dialog::StashSave { message, untracked, keep_index, files, .. } => {
                    text_input(ui, message, "Message (optional)");
                    ui.checkbox(untracked, "Include untracked files").pointer();
                    ui.checkbox(keep_index, "Keep staged changes in place").pointer();
                    ui.add_space(Space::XS);
                    let chosen = files.iter().filter(|f| f.1).count();
                    let mut all = chosen == files.len();
                    let label = format!("{chosen} of {} file(s)", files.len());
                    if ui.checkbox(&mut all, label).pointer().changed() {
                        files.iter_mut().for_each(|f| f.1 = all);
                    }
                    let row = ui.spacing().interact_size.y;
                    egui::ScrollArea::vertical().max_height(180.0).show_rows(
                        ui,
                        row,
                        files.len(),
                        |ui, range| {
                            for (change, on) in &mut files[range] {
                                let label = format!("{}   {}", change.kind.letter(), change.path);
                                ui.add_enabled(
                                    *untracked || change.kind != ChangeKind::Untracked,
                                    egui::Checkbox::new(on, label),
                                ).pointer();
                            }
                        },
                    );
                    can_confirm = files
                        .iter()
                        .any(|(c, on)| *on && (*untracked || c.kind != ChangeKind::Untracked));
                    enter_confirms = true;
                }
                Dialog::StashRename { index, old, message, .. } => {
                    ui.colored_label(p.text_dim, format!("Renaming stash@{{{index}}}"));
                    text_input(ui, message, "Stash message");
                    let new = message.trim();
                    can_confirm = !new.is_empty() && new != old.as_str();
                    enter_confirms = true;
                }
                Dialog::StashBranch { name, .. } => {
                    note(ui, "A branch is created where the stash was made.", p.text_dim);
                    can_confirm = name_input(ui, name, "Branch name");
                    enter_confirms = true;
                }
                Dialog::WorktreeAdd {
                    main, mode, branch, name, start, path, path_edited, ..
                } => {
                    ui.horizontal(|ui| {
                        ui.selectable_value(mode, TreeMode::NewBranch, "New branch");
                        ui.selectable_value(mode, TreeMode::Branch, "Existing branch");
                        ui.selectable_value(mode, TreeMode::Detached, "Detached");
                    });
                    let subject = match mode {
                        TreeMode::NewBranch => {
                            field(ui, "Branch name");
                            can_confirm = name_input(ui, name, "feature/…");
                            field(ui, "Starting from");
                            ref_combo(ui, "tree-start", start, true, branches);
                            name.clone()
                        }
                        TreeMode::Branch => {
                            field(ui, "Branch");
                            ref_combo(ui, "tree-branch", branch, false, branches);
                            can_confirm = !branch.is_empty();
                            branch.clone()
                        }
                        TreeMode::Detached => {
                            field(ui, "Tag or commit");
                            text_input(ui, start, "HEAD");
                            can_confirm = !start.trim().is_empty();
                            start.clone()
                        }
                    };
                    if !*path_edited {
                        *path = suggested_path(main, &subject);
                    }
                    field(ui, "Folder");
                    let (edited, pick) = folder_input(ui, path, "Folder of the new worktree");
                    *path_edited |= edited;
                    browse = pick;
                    can_confirm &= !path.trim().is_empty();
                    enter_confirms = true;
                }
                Dialog::WorktreeRemove { path, dirty, locked, force, .. } => {
                    note(ui, format!("Delete the folder {}?", path.display()), p.text);
                    note(ui, "The branch and its commits stay in the repository.", p.text_dim);
                    if *locked {
                        note(ui, "This worktree is locked. Unlock it first.", p.deleted);
                        can_confirm = false;
                    } else if *dirty > 0 {
                        let text =
                            format!("It has {dirty} uncommitted change(s) that would be lost.");
                        note(ui, text, p.deleted);
                        ui.checkbox(force, "Remove anyway and lose these changes").pointer();
                        can_confirm = *force;
                    }
                }
                Dialog::BulkRemoveWorktrees { targets, force, .. } => {
                    note(
                        ui,
                        format!("Delete {} worktree folder(s)?", targets.len()),
                        p.text,
                    );
                    note(ui, "The branches and their commits stay in the repository.", p.text_dim);
                    egui::ScrollArea::vertical()
                        .id_salt("bulk-del-worktrees")
                        .max_height(150.0)
                        .show(ui, |ui| {
                            for t in targets.iter() {
                                ui.horizontal(|ui| {
                                    ui.label(t.path.display().to_string());
                                    if t.locked {
                                        ui.label(RichText::new("locked").small().color(p.deleted));
                                    } else if t.dirty > 0 {
                                        ui.label(
                                            RichText::new(format!("{} changed", t.dirty))
                                                .small()
                                                .color(p.modified),
                                        );
                                    }
                                });
                            }
                        });
                    if targets.iter().any(|t| t.locked) {
                        note(ui, "Unlock locked worktree(s) first.", p.deleted);
                        can_confirm = false;
                    } else if targets.iter().any(|t| t.dirty > 0) {
                        ui.add_space(Space::XS);
                        ui.checkbox(force, "Remove anyway and lose uncommitted changes").pointer();
                        can_confirm = *force;
                    }
                }
                Dialog::WorktreeLock { path, reason, .. } => {
                    note(ui, path.display().to_string(), p.text_dim);
                    text_input(ui, reason, "Reason (optional)");
                    enter_confirms = true;
                }
                Dialog::Remote { name, url, .. } => {
                    field(ui, "Name");
                    let valid = name_input(ui, name, "origin");
                    field(ui, "URL");
                    text_input(ui, url, "https://… or git@…");
                    can_confirm = valid && !url.trim().is_empty();
                    enter_confirms = true;
                }
                Dialog::Clone {
                    url,
                    parent,
                    name,
                    name_edited,
                    recurse_submodules,
                    azure_org,
                    azure_filter,
                    azure_loading,
                    azure_repos,
                    github_host,
                    github_owner,
                    github_filter,
                    github_loading,
                    github_repos,
                } => {
                    egui::CollapsingHeader::new("Pick from Azure DevOps…")
                        .default_open(false)
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.add(
                                    egui::TextEdit::singleline(azure_org)
                                        .hint_text("https://dev.azure.com/myorg")
                                        .desired_width(290.0),
                                );
                                if ui
                                    .add_enabled(
                                        !*azure_loading && !azure_org.trim().is_empty(),
                                        egui::Button::new("Load repos"),
                                    )
                                    .clicked()
                                {
                                    *azure_loading = true;
                                    *azure_repos = None;
                                    load_az_org = Some(azure_org.trim().to_string());
                                }
                            });
                            if *azure_loading && azure_repos.is_none() {
                                ui.spinner();
                            } else if let Some(res) = azure_repos {
                                *azure_loading = false;
                                match res {
                                    Ok(list) => {
                                        let filter_resp = ui.add(
                                            egui::TextEdit::singleline(azure_filter)
                                                .hint_text("Filter repositories…")
                                                .desired_width(f32::INFINITY),
                                        );
                                        crate::ui::widgets::active_filter_border(
                                            ui,
                                            &filter_resp,
                                            !azure_filter.trim().is_empty(),
                                        );
                                        let needle = azure_filter.trim().to_lowercase();
                                        egui::ScrollArea::vertical()
                                            .id_salt("clone-az-repos")
                                            .max_height(140.0)
                                            .show(ui, |ui| {
                                                for r in list.iter().filter(|r| {
                                                    needle.is_empty()
                                                        || r.name.to_lowercase().contains(&needle)
                                                        || r.project.to_lowercase().contains(&needle)
                                                }) {
                                                    let label = format!("{} / {}", r.project, r.name);
                                                    if ui.selectable_label(url == &r.remote_url, label).clicked() {
                                                        *url = r.remote_url.clone();
                                                        if !*name_edited {
                                                            *name = clone_name(url);
                                                        }
                                                    }
                                                }
                                            });
                                    }
                                    Err(e) => {
                                        note(ui, e.as_str(), p.deleted);
                                    }
                                }
                            }
                        })
                        .header_response
                        .pointer();
                    egui::CollapsingHeader::new("Pick from GitHub…")
                        .default_open(false)
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.add(
                                    egui::TextEdit::singleline(github_host)
                                        .hint_text("github.com")
                                        .desired_width(120.0),
                                );
                                ui.add(
                                    egui::TextEdit::singleline(github_owner)
                                        .hint_text("owner / org (blank = my repos)")
                                        .desired_width(185.0),
                                );
                                if ui
                                    .add_enabled(!*github_loading, egui::Button::new("Load repos"))
                                    .clicked()
                                {
                                    *github_loading = true;
                                    *github_repos = None;
                                    load_gh_repos = Some((
                                        github_host.trim().to_string(),
                                        github_owner.trim().to_string(),
                                    ));
                                }
                            });
                            if *github_loading && github_repos.is_none() {
                                ui.spinner();
                            } else if let Some(res) = github_repos {
                                *github_loading = false;
                                match res {
                                    Ok(list) => {
                                        let filter_resp = ui.add(
                                            egui::TextEdit::singleline(github_filter)
                                                .hint_text("Filter repositories…")
                                                .desired_width(f32::INFINITY),
                                        );
                                        crate::ui::widgets::active_filter_border(
                                            ui,
                                            &filter_resp,
                                            !github_filter.trim().is_empty(),
                                        );
                                        let needle = github_filter.trim().to_lowercase();
                                        egui::ScrollArea::vertical()
                                            .id_salt("clone-gh-repos")
                                            .max_height(140.0)
                                            .show(ui, |ui| {
                                                for r in list.iter().filter(|r| {
                                                    needle.is_empty()
                                                        || r.full_name.to_lowercase().contains(&needle)
                                                }) {
                                                    let vis = if r.private { " (private)" } else { "" };
                                                    let label = format!("{}{vis}", r.full_name);
                                                    if ui.selectable_label(url == &r.clone_url, label).clicked() {
                                                        *url = r.clone_url.clone();
                                                        if !*name_edited {
                                                            *name = clone_name(url);
                                                        }
                                                    }
                                                }
                                            });
                                    }
                                    Err(e) => {
                                        note(ui, e.as_str(), p.deleted);
                                    }
                                }
                            }
                        })
                        .header_response
                        .pointer();
                    ui.add_space(Space::XS);
                    field(ui, "Repository URL or path");
                    if text_input(ui, url, "https://… or git@…").changed() && !*name_edited {
                        *name = clone_name(url);
                    }
                    field(ui, "Into folder");
                    browse = folder_input(ui, parent, "Parent folder").1;
                    field(ui, "Folder name");
                    *name_edited |= text_input(ui, name, "Name of the new folder").changed();
                    ui.add_space(Space::SM);
                    ui.checkbox(recurse_submodules, "Include submodules (--recurse-submodules)").pointer();
                    can_confirm = !url.trim().is_empty()
                        && !name.trim().is_empty()
                        && Path::new(parent.trim()).is_absolute();
                    enter_confirms = true;
                }
                Dialog::CreatePullRequest {
                    az,
                    source,
                    target,
                    title,
                    description,
                    is_draft,
                    work_items,
                } => {
                    note(ui, format!("{} · {} → {}", az.display_slug(), source, target), p.text_dim);
                    field(ui, "Source branch");
                    ref_combo(ui, "pr-source", source, false, branches);
                    field(ui, "Target branch");
                    ref_combo(ui, "pr-target", target, false, branches);
                    field(ui, "Title");
                    text_input(ui, title, "Pull request title");
                    field(ui, "Description");
                    ui.add(
                        egui::TextEdit::multiline(description)
                            .desired_rows(4)
                            .desired_width(f32::INFINITY)
                            .hint_text("Optional description…"),
                    );
                    field(ui, "Work Item IDs (comma-separated, optional)");
                    text_input(ui, work_items, "e.g. 12345, 12346");
                    ui.add_space(Space::XS);
                    ui.horizontal(|ui| {
                        ui.checkbox(is_draft, "Create as Draft").pointer();
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if crate::ui::widgets::external_small(ui, "Open in Browser instead").clicked() {
                                open_az_browser = Some(az.create_pr_url(source, Some(target)));
                            }
                        });
                    });
                    can_confirm = !source.trim().is_empty()
                        && !target.trim().is_empty()
                        && source.trim() != target.trim()
                        && !title.trim().is_empty();
                }
                Dialog::CreateGitHubPr {
                    gh,
                    source,
                    target,
                    title,
                    description,
                    is_draft,
                } => {
                    note(ui, format!("{} · {} → {}", gh.display_slug(), source, target), p.text_dim);
                    field(ui, "Source branch (head)");
                    ref_combo(ui, "gh-pr-source", source, false, branches);
                    field(ui, "Target branch (base)");
                    ref_combo(ui, "gh-pr-target", target, false, branches);
                    field(ui, "Title");
                    text_input(ui, title, "Pull request title");
                    field(ui, "Description");
                    ui.add(
                        egui::TextEdit::multiline(description)
                            .desired_rows(4)
                            .desired_width(f32::INFINITY)
                            .hint_text("Optional description…"),
                    );
                    ui.add_space(Space::XS);
                    ui.horizontal(|ui| {
                        ui.checkbox(is_draft, "Create as Draft").pointer();
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if crate::ui::widgets::external_small(ui, "Open on GitHub instead").clicked() {
                                open_gh_browser = Some(gh.create_pr_url(source, Some(target)));
                            }
                        });
                    });
                    can_confirm = !source.trim().is_empty()
                        && !target.trim().is_empty()
                        && source.trim() != target.trim()
                        && !title.trim().is_empty();
                }
                Dialog::Leave(_) => {
                    note(
                        ui,
                        "What you have done in the open editor (conflict choices or the rebase \
                         plan) is not saved yet and will be lost.",
                        p.text,
                    );
                }
                Dialog::Init { path } => {
                    note(ui, "Runs git init in this folder (created if needed).", p.text_dim);
                    browse = folder_input(ui, path, "Folder").1;
                    can_confirm = Path::new(path.trim()).is_absolute();
                    enter_confirms = true;
                }
                Dialog::SubmoduleAdd { url, path, path_edited, branch, .. } => {
                    field(ui, "Repository URL");
                    if text_input(ui, url, "https://github.com/org/repo.git").changed() && !*path_edited {
                        let name = url
                            .trim()
                            .trim_end_matches('/')
                            .rsplit('/')
                            .next()
                            .unwrap_or("")
                            .trim_end_matches(".git");
                        if !name.is_empty() {
                            *path = format!("libs/{name}");
                        }
                    }
                    field(ui, "Path in repository");
                    *path_edited |= text_input(ui, path, "e.g. libs/core").changed();
                    field(ui, "Branch (optional)");
                    text_input(ui, branch, "Default branch");
                    can_confirm = !url.trim().is_empty() && !path.trim().is_empty();
                    enter_confirms = true;
                }
                Dialog::SubmoduleEdit { path, old_url, url, old_branch, branch, sync, .. } => {
                    ui.colored_label(p.text_dim, format!("Submodule: {path}"));
                    field(ui, "Repository URL");
                    text_input(ui, url, "https://github.com/org/repo.git");
                    field(ui, "Tracked branch (leave empty for default)");
                    text_input(ui, branch, "Default branch");
                    let url_changed = url.trim() != old_url.trim();
                    let branch_changed = branch.trim() != old_branch.trim();
                    if url_changed {
                        ui.add_space(Space::SM);
                        ui.checkbox(sync, "Sync URL into local .git/config (git submodule sync)").pointer();
                    }
                    can_confirm = !url.trim().is_empty() && (url_changed || branch_changed);
                    enter_confirms = true;
                }
                Dialog::NewRepoGroup { name, .. } => {
                    field(ui, "Group name");
                    text_input(ui, name, "e.g. Work, Backend, Clients");
                    can_confirm = !name.trim().is_empty();
                    enter_confirms = true;
                }
                Dialog::RenameRepoGroup { old_name, name, .. } => {
                    ui.colored_label(p.text_dim, format!("Renaming {old_name}"));
                    field(ui, "New group name");
                    text_input(ui, name, "Group name");
                    can_confirm = !name.trim().is_empty() && name.trim() != old_name;
                    enter_confirms = true;
                }
                Dialog::DeleteRepoGroup {
                    id,
                    name,
                    repo_count,
                    subgroup_count,
                    action: del_action,
                    target_group_id,
                } => {
                    let mut summary = format!("Delete group \"{name}\"?");
                    if *repo_count > 0 || *subgroup_count > 0 {
                        let mut parts = Vec::new();
                        if *repo_count > 0 {
                            let noun = if *repo_count == 1 { "repository" } else { "repositories" };
                            parts.push(format!("{repo_count} {noun}"));
                        }
                        if *subgroup_count > 0 {
                            let noun = if *subgroup_count == 1 { "subgroup" } else { "subgroups" };
                            parts.push(format!("{subgroup_count} {noun}"));
                        }
                        summary.push_str(&format!(" It contains {}.", parts.join(" and ")));
                    }
                    ui.add(egui::Label::new(summary).wrap());
                    ui.add_space(Space::SM);

                    let other_groups: Vec<(String, String, usize)> = self
                        .hierarchical_groups()
                        .into_iter()
                        .filter(|(gid, _, _)| !self.config.is_group_descendant(gid, id))
                        .collect();
                    if target_group_id.is_none() {
                        *target_group_id = other_groups.first().map(|(gid, _, _)| gid.clone());
                    }

                    ui.radio_value(
                        del_action,
                        DeleteGroupAction::Ungroup,
                        "Move repositories out of group",
                    ).pointer();
                    ui.add_enabled_ui(!other_groups.is_empty(), |ui| {
                        ui.radio_value(
                            del_action,
                            DeleteGroupAction::MoveToGroup,
                            "Move repositories to another group",
                        ).pointer();
                    });
                    if *del_action == DeleteGroupAction::MoveToGroup && !other_groups.is_empty() {
                        ui.indent("delete-group-target-indent", |ui| {
                            let selected_label = target_group_id
                                .as_deref()
                                .and_then(|tid| {
                                    other_groups.iter().find(|(gid, _, _)| gid == tid)
                                })
                                .map(|(_, gname, _)| gname.as_str())
                                .unwrap_or("Select group…");
                            egui::ComboBox::from_id_salt("delete-group-target")
                                .selected_text(selected_label)
                                .width(260.0)
                                .show_ui(ui, |ui| {
                                    for (gid, gname, gdepth) in &other_groups {
                                        let label = format!("{}{gname}", "  ".repeat(*gdepth));
                                        ui.selectable_value(
                                            target_group_id,
                                            Some(gid.clone()),
                                            label,
                                        );
                                    }
                                })
                                .response
                                .pointer();
                        });
                    }
                    ui.radio_value(
                        del_action,
                        DeleteGroupAction::RemoveRepos,
                        "Also remove repositories from list",
                    ).pointer();
                    if *del_action == DeleteGroupAction::RemoveRepos {
                        ui.add_space(Space::XS);
                        note(
                            ui,
                            "Repositories are only removed from NightGit; no files on disk are deleted.",
                            p.text_dim,
                        );
                    }
                    can_confirm = *del_action != DeleteGroupAction::MoveToGroup
                        || target_group_id.is_some();
                }
            }
            if enter_confirms && can_confirm && ui.input(|i| i.key_pressed(Key::Enter)) {
                confirmed = true;
            }

            ui.add_space(Space::LG);
            if let Dialog::PurgeProgress { progress, cancel, .. } = &mut dialog {
                let cancelling = progress.lock().is_ok_and(|g| g.cancelling);
                ui.horizontal(|ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let text = if cancelling { "Cancelling…" } else { "Cancel" };
                        let btn = egui::Button::new(text).min_size(vec2(96.0, 32.0));
                        if ui.add_enabled(!cancelling, btn).clicked() {
                            cancel.store(true, Ordering::Relaxed);
                            if let Ok(mut g) = progress.lock() {
                                g.cancelling = true;
                            }
                        }
                    });
                });
            } else {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 10.0;
                    ui.spacing_mut().button_padding = vec2(14.0, 6.0);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let fill = if danger { p.danger_fill } else { p.accent_fill };
                        let button = egui::Button::new(
                            RichText::new(action).color(p.accent_text).font(semibold(TextSize::MD)),
                        )
                        .fill(fill)
                        .stroke(egui::Stroke::NONE)
                        .min_size(vec2(96.0, 32.0));
                        confirmed |= ui.add_enabled(can_confirm, button).clicked();
                        cancelled = ui
                            .add(egui::Button::new("Cancel").min_size(vec2(84.0, 32.0)))
                            .clicked();
                    });
                });
            }
        });

        if browse {
            self.browse = true;
        }
        if let Some(org_url) = load_az_org {
            self.jobs.list_azure_org_repos(org_url);
        }
        if let Some((host, owner)) = load_gh_repos {
            self.jobs.list_github_repos(host, owner);
        }
        if let Some(url) = open_az_browser {
            self.open_azure_url(&url);
            cancelled = true;
        }
        if let Some(url) = open_gh_browser {
            self.open_github_url(&url);
            cancelled = true;
        }
        if confirmed {
            self.apply_dialog(ctx, dialog);
        } else if matches!(dialog, Dialog::PurgeProgress { .. })
            || (!cancelled && !modal.should_close())
        {
            self.dialog = Some(dialog);
        }
    }

    fn apply_dialog(&mut self, ctx: &egui::Context, dialog: Dialog) {
        match dialog {
            Dialog::AdvancedCommit {
                repo,
                message,
                author_name,
                author_email,
                author_date,
                committer_same_as_author,
                committer_name,
                committer_email,
                committer_date,
                amend,
                stage_all,
                signoff,
                allow_empty,
                no_verify,
                gpg_sign,
                signing_configured,
                then,
                ..
            } => {
                let opt = |s: &str| {
                    let t = s.trim();
                    (!t.is_empty()).then(|| t.to_owned())
                };
                let (c_name, c_email, c_date) = if committer_same_as_author {
                    (opt(&author_name), opt(&author_email), opt(&author_date))
                } else {
                    (opt(&committer_name), opt(&committer_email), opt(&committer_date))
                };
                let trimmed_msg = message.trim().to_owned();
                let opts = CommitOptions {
                    message: trimmed_msg.clone(),
                    amend,
                    author_name: opt(&author_name),
                    author_email: opt(&author_email),
                    author_date: opt(&author_date),
                    committer_name: c_name,
                    committer_email: c_email,
                    committer_date: c_date,
                    signoff,
                    allow_empty,
                    no_verify,
                    gpg_sign: (gpg_sign != signing_configured).then_some(gpg_sign),
                };
                self.run_op(
                    repo,
                    Op::Commit {
                        message: trimmed_msg,
                        amend,
                        stage_all,
                        then,
                        options: Some(opts),
                    },
                )
            }
            Dialog::Confirm { repo, op, .. } => self.run_op(repo, op),
            Dialog::Discard { repo, changes } => self.run_op(repo, Op::Discard(changes)),
            Dialog::PurgeAndIgnore { repo, patterns } => {
                let progress = Arc::new(Mutex::new(PurgeProgress::default()));
                let cancel = Arc::new(AtomicBool::new(false));
                self.run_op(
                    repo,
                    Op::PurgeAndIgnore {
                        patterns: patterns.clone(),
                        progress: Arc::clone(&progress),
                        cancel: Arc::clone(&cancel),
                    },
                );
                self.dialog = Some(Dialog::PurgeProgress { patterns, progress, cancel });
            }
            Dialog::PurgeProgress { .. } => {}
            Dialog::DeleteBranch { repo, name, force } => {
                self.run_op(repo, Op::DeleteBranch { name, force })
            }
            Dialog::NewBranch { repo, start, name, switch } => {
                let op = if switch {
                    Op::CreateBranch { name, start }
                } else {
                    Op::CreateBranchOnly { name, start }
                };
                self.run_op(repo, op)
            }
            Dialog::RenameBranch { repo, old, name } => {
                self.run_op(repo, Op::RenameBranch { old, new: name })
            }
            Dialog::NewTag { repo, hash, name, message } => self.run_op(
                repo,
                Op::CreateTag { name, hash, message: message.trim().to_owned() },
            ),
            Dialog::Checkout { repo, target, carry } => {
                let op = if carry { Op::CheckoutCarry(target) } else { Op::Checkout(target) };
                self.run_op(repo, op)
            }
            Dialog::Merge { repo, rev, mut options, message, .. } => {
                let commits =
                    !matches!(options.mode, MergeMode::Squash | MergeMode::FastForwardOnly);
                options.no_commit &= commits;
                options.message =
                    Some(message.trim().to_owned()).filter(|m| commits && !m.is_empty());
                self.run_op(repo, Op::Merge { rev, options })
            }
            Dialog::Cleanup { repo, items } => {
                let list = items
                    .into_iter()
                    .filter(|i| i.checked)
                    .map(|i| (i.name, !i.merged))
                    .collect();
                self.run_op(repo, Op::DeleteBranches(list))
            }
            Dialog::BulkDeleteBranches { repo, local, remote, force } => {
                let local_ops: Vec<(String, bool)> =
                    local.into_iter().map(|(name, merged)| (name, !merged && force)).collect();
                match (local_ops.is_empty(), remote.is_empty()) {
                    (false, true) => self.run_op(repo, Op::DeleteBranches(local_ops)),
                    (true, false) => self.run_op(repo, Op::DeleteRemoteBranches(remote)),
                    (false, false) => self.run_op(
                        repo,
                        Op::DeleteBranchesAndRemotes { local: local_ops, remote },
                    ),
                    (true, true) => {}
                }
            }
            Dialog::StashSave { repo, message, untracked, keep_index, files } => {
                let usable = |c: &FileChange| untracked || c.kind != ChangeKind::Untracked;
                let everything = files.iter().all(|(c, on)| *on || !usable(c));
                let mut paths = Vec::new();
                if !everything {
                    for (change, _) in files.iter().filter(|(c, on)| *on && usable(c)) {
                        paths.push(change.path.clone());
                        if change.kind == ChangeKind::Renamed {
                            paths.extend(change.old_path.clone());
                        }
                    }
                }
                let options = StashOptions {
                    message: message.trim().to_owned(),
                    include_untracked: untracked,
                    keep_index,
                    paths,
                };
                self.run_op(repo, Op::StashSave(options))
            }
            Dialog::StashRename { repo, index, hash, message, .. } => {
                self.run_op(repo, Op::StashRename { index, hash, message })
            }
            Dialog::StashBranch { repo, index, hash, name } => {
                self.run_op(repo, Op::StashBranch { name, index, hash })
            }
            Dialog::WorktreeAdd { repo, mode, branch, name, start, path, .. } => {
                let target = match mode {
                    TreeMode::Branch => WorktreeTarget::Branch(branch),
                    TreeMode::NewBranch => WorktreeTarget::NewBranch { name, start },
                    TreeMode::Detached => WorktreeTarget::Detached(start.trim().to_owned()),
                };
                let path = PathBuf::from(path.trim());
                self.run_op(repo, Op::WorktreeAdd { path, target })
            }
            Dialog::WorktreeRemove { repo, path, force, .. } => {
                self.run_op(repo, Op::WorktreeRemove { path, force })
            }
            Dialog::BulkRemoveWorktrees { repo, targets, force } => {
                let paths = targets.into_iter().map(|t| t.path).collect();
                self.worktree_selected.clear();
                self.run_op(repo, Op::WorktreeRemoveBulk { paths, force })
            }
            Dialog::WorktreeLock { repo, path, reason } => {
                let reason = reason.trim().to_owned();
                self.run_op(repo, Op::WorktreeLock { path, reason })
            }
            Dialog::Remote { repo, existing, name, url } => {
                let url = url.trim().to_owned();
                let op = match existing {
                    None => Op::RemoteAdd { name, url },
                    Some(old) => Op::RemoteEdit {
                        url: Some(url).filter(|u| *u != old.fetch_url),
                        old: old.name,
                        name,
                    },
                };
                self.run_op(repo, op)
            }
            Dialog::Clone { url, parent, name, recurse_submodules, .. } => {
                let dest = Path::new(parent.trim()).join(name.trim());
                self.cloning += 1;
                self.toasts.push(ToastKind::Info, format!("Cloning into {}", name.trim()), "");
                self.jobs.clone_repo(url.trim().to_owned(), dest, recurse_submodules);
            }
            Dialog::CreatePullRequest {
                az,
                source,
                target,
                title,
                description,
                is_draft,
                work_items,
            } => {
                let work_item_ids: Vec<u64> = work_items
                    .split([',', ' ', '#'])
                    .filter_map(|s| s.trim().parse::<u64>().ok())
                    .collect();
                self.toasts.push(ToastKind::Info, "Creating Pull Request…", title.trim());
                self.jobs.create_azure_pr(
                    az,
                    CreatePrRequest {
                        source_branch: source.trim().to_string(),
                        target_branch: target.trim().to_string(),
                        title: title.trim().to_string(),
                        description: description.trim().to_string(),
                        is_draft,
                        work_item_ids,
                    },
                );
            }
            Dialog::CreateGitHubPr {
                gh,
                source,
                target,
                title,
                description,
                is_draft,
            } => {
                self.toasts.push(ToastKind::Info, "Creating GitHub Pull Request…", title.trim());
                self.jobs.create_github_pr(
                    gh,
                    GhCreatePrRequest {
                        title: title.trim().to_string(),
                        body: description.trim().to_string(),
                        head: source.trim().to_string(),
                        base: target.trim().to_string(),
                        draft: is_draft,
                    },
                );
            }
            Dialog::Init { path } => self.jobs.init_repo(PathBuf::from(path.trim())),
            Dialog::SubmoduleAdd { repo, url, path, branch, .. } => {
                let branch = (!branch.trim().is_empty()).then(|| branch.trim().to_owned());
                self.run_op(
                    repo,
                    Op::SubmoduleAdd {
                        url: url.trim().to_owned(),
                        path: path.trim().to_owned(),
                        branch,
                    },
                )
            }
            Dialog::SubmoduleEdit { repo, path, old_url, url, old_branch, branch, sync } => {
                let new_url = (url.trim() != old_url.trim()).then(|| url.trim().to_owned());
                let new_branch = (branch.trim() != old_branch.trim()).then(|| {
                    let b = branch.trim();
                    (!b.is_empty()).then(|| b.to_owned())
                });
                self.run_op(
                    repo,
                    Op::SubmoduleEdit {
                        path,
                        url: new_url,
                        branch: new_branch,
                        sync,
                    },
                )
            }
            Dialog::NewRepoGroup { parent_id, name, repos_to_assign } => {
                let id = self.config.create_group(name.trim().to_owned(), parent_id);
                if !repos_to_assign.is_empty() {
                    let mut next_order = self.config.next_level_order(&Some(id.clone()));
                    for repo_path in repos_to_assign {
                        if let Some(entry) =
                            self.config.repos.iter_mut().find(|r| r.path == repo_path)
                        {
                            entry.favorite = false;
                            entry.group_id = Some(id.clone());
                            entry.order = next_order;
                            next_order += 1;
                        }
                    }
                }
                self.save_config();
            }
            Dialog::RenameRepoGroup { id, name, .. } => {
                self.config.rename_group(&id, name.trim().to_owned());
                self.save_config();
            }
            Dialog::DeleteRepoGroup {
                id,
                action,
                target_group_id,
                ..
            } => {
                match action {
                    DeleteGroupAction::Ungroup => {
                        self.config.delete_group_to(&id, None);
                    }
                    DeleteGroupAction::MoveToGroup => {
                        self.config.delete_group_to(&id, target_group_id);
                    }
                    DeleteGroupAction::RemoveRepos => {
                        let removed = self.config.delete_group_and_repos(&id);
                        self.finish_removed_repos(ctx, &removed);
                        if !removed.is_empty() {
                            self.toasts.push(
                                crate::ui::toasts::ToastKind::Info,
                                format!("Removed {} repository(ies) from the list", removed.len()),
                                "No files were deleted.",
                            );
                        }
                    }
                }
                self.save_config();
            }
            Dialog::Leave(then) => {
                self.view.overlay = None;
                then(self);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{clone_name, valid_ref_name};

    #[test]
    fn ref_names() {
        assert!(valid_ref_name("feature/new-ui"));
        for bad in ["", "-x", "a b", "a..b", "a/", "x.lock", "a:b"] {
            assert!(!valid_ref_name(bad), "{bad}");
        }
    }

    #[test]
    fn clone_names() {
        for url in
            ["https://x.test/g/app.git", "git@host:g/app", "C:\\repos\\app\\", "/srv/app/.git"]
        {
            assert_eq!(clone_name(url), "app", "{url}");
        }
    }
}
