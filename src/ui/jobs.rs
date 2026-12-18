//! Background execution. Every git call goes through here; results arrive as [`Msg`].
use crate::azure::{
    self, AzureRepo,
    api::{AzureProjectRepo, CreatePrRequest, PrThread, PullRequest, RepoOverview, WorkItem},
};
use crate::github::{
    self, GitHubRepo,
    api::{
        GhCreatePrRequest, GhIssue, GhMergeMethod, GhPrComment, GhPullRequest, GhRepoInfo,
        GhRepoOverview, GhWorkflowRun,
    },
};
use crate::git::{
    self, BranchInfo, BulkOp, BulkResult, CheckoutOutcome, CommitOptions, Comparison, GitResult,
    MergeOptions, MergeOutcome, MergePreview, Remote, Stash, StashOptions, StashOutcome,
    Submodule, Worktree, WorktreeTarget,
};
use crate::launcher::Tool;
use crate::model::*;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

/// A write operation on a repository.
#[derive(Clone, Debug)]
pub enum Op {
    Stage(Vec<String>),
    StageAll,
    Unstage(Vec<String>),
    UnstageAll,
    UnstageAmend(Vec<String>),
    UnstageAllAmend,
    Discard(Vec<FileChange>),
    AddToGitignore(Vec<String>),
    PurgeAndIgnore {
        patterns: Vec<String>,
        progress: Arc<Mutex<git::PurgeProgress>>,
        cancel: Arc<AtomicBool>,
    },
    Commit {
        message: String,
        amend: bool,
        stage_all: bool,
        then: Then,
        options: Option<CommitOptions>,
    },
    /// Pull (if there is an upstream), then push.
    Sync,
    UndoCommit,
    Checkout(String),
    /// Checkout that stashes the uncommitted changes and brings them along.
    CheckoutCarry(String),
    CreateBranch { name: String, start: String },
    CreateBranchOnly { name: String, start: String },
    Fetch,
    AutoFetch,
    Pull,
    PullRebase,
    PullBranch { branch: String },
    Push,
    ForcePush,
    PushTags(String),
    Publish { branch: String, remote: String },
    SetUpstream { branch: String, upstream: Option<String> },
    StashPush,
    StashPop,
    StashSave(StashOptions),
    StashApply { index: usize, hash: String },
    StashPopAt { index: usize, hash: String },
    StashDrop { index: usize, hash: String },
    StashBranch { name: String, index: usize, hash: String },
    StashRename { index: usize, hash: String, message: String },
    Merge { rev: String, options: MergeOptions },
    Rebase(String),
    CherryPick(String),
    Revert(String),
    Reset(String, ResetMode),
    DeleteBranch { name: String, force: bool },
    /// Cleanup: (name, force).
    DeleteBranches(Vec<(String, bool)>),
    DeleteRemoteBranch(String),
    DeleteRemoteBranches(Vec<String>),
    DeleteBranchesAndRemotes { local: Vec<(String, bool)>, remote: Vec<String> },
    RenameBranch { old: String, new: String },
    CreateTag { name: String, hash: String, message: String },
    DeleteTag(String),
    Continue,
    Skip,
    Abort,
    /// Leave conflicts that belong to no merge / rebase.
    ResetConflicts,
    WorktreeAdd { path: PathBuf, target: WorktreeTarget },
    WorktreeRemove { path: PathBuf, force: bool },
    WorktreeRemoveBulk { paths: Vec<PathBuf>, force: bool },
    WorktreePrune,
    WorktreeLock { path: PathBuf, reason: String },
    WorktreeUnlock(PathBuf),
    RemoteAdd { name: String, url: String },
    RemoteRemove(String),
    /// Rename and / or change the URL.
    RemoteEdit { old: String, name: String, url: Option<String> },
    SubmoduleAdd { url: String, path: String, branch: Option<String> },
    SubmoduleInit(Option<String>),
    SubmoduleUpdate { path: Option<String>, init: bool, recursive: bool, remote: bool, force: bool },
    SubmoduleSync { path: Option<String>, recursive: bool },
    SubmoduleEdit {
        path: String,
        url: Option<String>,
        branch: Option<Option<String>>,
        sync: bool,
    },
    SubmoduleAbsorbGitDirs(Option<String>),
    SubmoduleDeinit { path: String, force: bool },
    SubmoduleRemove(String),
}

/// What follows a successful commit.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Then {
    #[default]
    Nothing,
    Push,
    Sync,
}

/// What a finished operation has to tell.
#[derive(Default)]
pub struct Done {
    pub text: String,
    /// Stopped on (or left behind) conflicts.
    pub conflicts: bool,
    /// Commit message to put back into the commit box.
    pub draft: Option<String>,
}

impl From<String> for Done {
    fn from(text: String) -> Self {
        Done { text, ..Default::default() }
    }
}

fn conflicted(text: impl Into<String>) -> Done {
    Done { text: text.into(), conflicts: true, draft: None }
}

fn has_conflicts(repo: &Path) -> bool {
    git::status(repo).is_ok_and(|s| s.unstaged.iter().any(|c| c.kind == ChangeKind::Conflicted))
}

impl Op {
    /// Short index operations are serialized on one thread; everything else may be slow
    /// (hooks, network, large checkouts) and gets its own thread and a spinner.
    pub fn is_long(&self) -> bool {
        !matches!(
            self,
            Op::Stage(_)
                | Op::StageAll
                | Op::Unstage(_)
                | Op::UnstageAll
                | Op::UnstageAmend(_)
                | Op::UnstageAllAmend
                | Op::Discard(_)
                | Op::AddToGitignore(_)
        )
    }

    /// Talks to a remote without touching the index or working tree.
    pub fn is_remote_only(&self) -> bool {
        matches!(
            self,
            Op::Fetch
                | Op::AutoFetch
                | Op::Push
                | Op::ForcePush
                | Op::PushTags(_)
                | Op::Publish { .. }
                | Op::PullBranch { .. }
                | Op::DeleteRemoteBranch(_)
                | Op::DeleteRemoteBranches(_)
        )
    }

    /// Must not run next to a fetch or push.
    pub fn needs_idle_network(&self) -> bool {
        self.is_remote_only()
            || matches!(
                self,
                Op::Pull
                    | Op::PullRebase
                    | Op::Sync
                    | Op::DeleteBranchesAndRemotes { .. }
                    | Op::SubmoduleAdd { .. }
                    | Op::SubmoduleUpdate { .. }
            )
    }

    pub fn label(&self) -> &'static str {
        match self {
            Op::Stage(_) | Op::StageAll => "Stage",
            Op::Unstage(_) | Op::UnstageAll | Op::UnstageAmend(_) | Op::UnstageAllAmend => "Unstage",
            Op::Discard(_) => "Discard",
            Op::AddToGitignore(_) => "Add to .gitignore",
            Op::PurgeAndIgnore { .. } => "Purge from Git & .gitignore",
            Op::Commit { .. } => "Commit",
            Op::Sync => "Sync",
            Op::UndoCommit => "Undo last commit",
            Op::Checkout(_) | Op::CheckoutCarry(_) => "Checkout",
            Op::CreateBranch { .. } | Op::CreateBranchOnly { .. } => "Create branch",
            Op::Fetch | Op::AutoFetch => "Fetch",
            Op::Pull => "Pull",
            Op::PullRebase => "Pull (rebase)",
            Op::PullBranch { .. } => "Pull (fast-forward)",
            Op::Push => "Push",
            Op::ForcePush => "Force push",
            Op::PushTags(_) => "Push tags",
            Op::Publish { .. } => "Publish branch",
            Op::SetUpstream { .. } => "Set upstream",
            Op::StashPush | Op::StashSave(_) => "Stash",
            Op::StashPop | Op::StashPopAt { .. } => "Stash pop",
            Op::StashApply { .. } => "Stash apply",
            Op::StashDrop { .. } => "Stash drop",
            Op::StashBranch { .. } => "Stash branch",
            Op::StashRename { .. } => "Rename stash",
            Op::Merge { .. } => "Merge",
            Op::Rebase(_) => "Rebase",
            Op::CherryPick(_) => "Cherry-pick",
            Op::Revert(_) => "Revert",
            Op::Reset(..) => "Reset",
            Op::DeleteBranch { .. } => "Delete branch",
            Op::DeleteBranches(_) | Op::DeleteBranchesAndRemotes { .. } => "Delete branches",
            Op::DeleteRemoteBranch(_) => "Delete remote branch",
            Op::DeleteRemoteBranches(_) => "Delete remote branches",
            Op::RenameBranch { .. } => "Rename branch",
            Op::CreateTag { .. } => "Create tag",
            Op::DeleteTag(_) => "Delete tag",
            Op::Continue => "Continue",
            Op::Skip => "Skip",
            Op::Abort => "Abort",
            Op::ResetConflicts => "Reset conflicts",
            Op::WorktreeAdd { .. } => "Add worktree",
            Op::WorktreeRemove { .. } => "Remove worktree",
            Op::WorktreeRemoveBulk { .. } => "Remove worktrees",
            Op::WorktreePrune => "Prune worktrees",
            Op::WorktreeLock { .. } => "Lock worktree",
            Op::WorktreeUnlock(_) => "Unlock worktree",
            Op::RemoteAdd { .. } => "Add remote",
            Op::RemoteRemove(_) => "Remove remote",
            Op::RemoteEdit { .. } => "Edit remote",
            Op::SubmoduleAdd { .. } => "Add submodule",
            Op::SubmoduleInit(_) => "Init submodule",
            Op::SubmoduleUpdate { .. } => "Update submodules",
            Op::SubmoduleSync { .. } => "Sync submodules",
            Op::SubmoduleEdit { .. } => "Edit submodule",
            Op::SubmoduleAbsorbGitDirs(_) => "Absorb submodule git dirs",
            Op::SubmoduleDeinit { .. } => "Deinit submodule",
            Op::SubmoduleRemove(_) => "Remove submodule",
        }
    }

    /// Title of the success toast; `None` for quiet operations.
    pub fn success(&self) -> Option<String> {
        Some(match self {
            Op::Stage(_)
            | Op::StageAll
            | Op::Unstage(_)
            | Op::UnstageAll
            | Op::UnstageAmend(_)
            | Op::UnstageAllAmend
            | Op::AutoFetch => return None,
            Op::Discard(c) => format!("Discarded changes in {} file(s)", c.len()),
            Op::AddToGitignore(p) => {
                if p.len() == 1 {
                    format!("Added {} to .gitignore", p[0])
                } else {
                    format!("Added {} entries to .gitignore", p.len())
                }
            }
            Op::PurgeAndIgnore { patterns: p, .. } => {
                if p.len() == 1 {
                    format!("Purged {} from Git, disk & history", p[0])
                } else {
                    format!("Purged {} entries from Git, disk & history", p.len())
                }
            }
            Op::Commit { amend: true, .. } => "Commit amended".into(),
            Op::Commit { .. } => "Committed".into(),
            Op::UndoCommit => "Last commit undone".into(),
            Op::Sync => "Sync finished".into(),
            Op::Checkout(t) | Op::CheckoutCarry(t) => format!("Checked out {}", short(t)),
            Op::CreateBranch { name, .. } => format!("Created and switched to {name}"),
            Op::CreateBranchOnly { name, .. } => format!("Created branch {name}"),
            Op::Fetch => "Fetch finished".into(),
            Op::Pull | Op::PullRebase => "Pull finished".into(),
            Op::PullBranch { branch } => format!("Pulled {branch}"),
            Op::Push => "Push finished".into(),
            Op::ForcePush => "Force push finished".into(),
            Op::PushTags(r) => format!("Tags pushed to {r}"),
            Op::Publish { branch, .. } => format!("Published {branch}"),
            Op::SetUpstream { branch, upstream: Some(u) } => format!("{branch} now tracks {u}"),
            Op::SetUpstream { branch, upstream: None } => format!("{branch} no longer tracks"),
            Op::StashPush | Op::StashSave(_) => "Changes stashed".into(),
            Op::StashPop | Op::StashPopAt { .. } => "Stash popped".into(),
            Op::StashApply { .. } => "Stash applied".into(),
            Op::StashDrop { .. } => "Stash dropped".into(),
            Op::StashRename { .. } => "Stash renamed".into(),
            Op::StashBranch { name, .. } => format!("Stash restored on {name}"),
            Op::Merge { rev, .. } => format!("Merged {}", short(rev)),
            Op::Rebase(r) => format!("Rebased onto {}", short(r)),
            Op::CherryPick(h) => format!("Cherry-picked {}", short(h)),
            Op::Revert(h) => format!("Reverted {}", short(h)),
            Op::Reset(h, _) => format!("Reset to {}", short(h)),
            Op::DeleteBranch { name, .. } => format!("Deleted branch {name}"),
            Op::DeleteBranches(list) => format!("Deleted {} branch(es)", list.len()),
            Op::DeleteRemoteBranch(name) => format!("Deleted remote branch {name}"),
            Op::DeleteRemoteBranches(list) => format!("Deleted {} remote branch(es)", list.len()),
            Op::DeleteBranchesAndRemotes { local, remote } => format!(
                "Deleted {} local and {} remote branch(es)",
                local.len(),
                remote.len()
            ),
            Op::RenameBranch { new, .. } => format!("Renamed branch to {new}"),
            Op::CreateTag { name, .. } => format!("Created tag {name}"),
            Op::DeleteTag(name) => format!("Deleted tag {name}"),
            Op::Continue => "Operation continued".into(),
            Op::Skip => "Commit skipped".into(),
            Op::Abort => "Operation aborted".into(),
            Op::ResetConflicts => "Conflicted state reset".into(),
            Op::WorktreeAdd { .. } => "Worktree added".into(),
            Op::WorktreeRemove { .. } => "Worktree removed".into(),
            Op::WorktreeRemoveBulk { paths, .. } => format!("Removed {} worktree(s)", paths.len()),
            Op::WorktreePrune => "Worktrees pruned".into(),
            Op::WorktreeLock { .. } => "Worktree locked".into(),
            Op::WorktreeUnlock(_) => "Worktree unlocked".into(),
            Op::RemoteAdd { name, .. } => format!("Added remote {name}"),
            Op::RemoteRemove(name) => format!("Removed remote {name}"),
            Op::RemoteEdit { name, .. } => format!("Updated remote {name}"),
            Op::SubmoduleAdd { path, .. } => format!("Added submodule {path}"),
            Op::SubmoduleInit(_) => "Submodule initialized".into(),
            Op::SubmoduleUpdate { .. } => "Submodules updated".into(),
            Op::SubmoduleSync { .. } => "Submodules synced".into(),
            Op::SubmoduleEdit { path, .. } => format!("Updated submodule {path}"),
            Op::SubmoduleAbsorbGitDirs(_) => "Absorbed submodule git dirs".into(),
            Op::SubmoduleDeinit { path, .. } => format!("Deinitialized submodule {path}"),
            Op::SubmoduleRemove(path) => format!("Removed submodule {path}"),
        })
    }

    fn run(&self, repo: &Path) -> GitResult<Done> {
        match self.execute(repo) {
            // Stopping on conflicts is not a failure: the user resolves them next.
            Err(e)
                if matches!(
                    self,
                    Op::Pull
                        | Op::Sync
                        | Op::PullRebase
                        | Op::Rebase(_)
                        | Op::CherryPick(_)
                        | Op::Revert(_)
                        | Op::StashPop
                        | Op::Continue
                        | Op::Skip
                ) && has_conflicts(repo) =>
            {
                Ok(conflicted(e))
            }
            Ok(mut done) => {
                // These can succeed and still leave conflicts (re-applied changes).
                if matches!(self, Op::PullRebase | Op::Pull) && has_conflicts(repo) {
                    done.conflicts = true;
                }
                Ok(done)
            }
            Err(e) => Err(e),
        }
    }

    fn execute(&self, repo: &Path) -> GitResult<Done> {
        let quiet = |r: GitResult<()>| r.map(|()| Done::default());
        let text = |r: GitResult<String>| r.map(Done::from);
        let stash = |r: GitResult<StashOutcome>| {
            r.map(|o| match o {
                StashOutcome::Applied => Done::default(),
                StashOutcome::Conflicts(files) => conflicted(format!(
                    "The stash was kept. Conflicts in:\n{}",
                    files.join("\n")
                )),
            })
        };
        match self {
            Op::Stage(p) => quiet(git::stage(repo, p)),
            Op::StageAll => quiet(git::stage_all(repo)),
            Op::Unstage(p) => quiet(git::unstage(repo, p)),
            Op::UnstageAll => quiet(git::unstage_all(repo)),
            Op::UnstageAmend(p) => quiet(git::unstage_amend(repo, p)),
            Op::UnstageAllAmend => quiet(git::unstage_all_amend(repo)),
            Op::Discard(c) => quiet(git::discard(repo, c)),
            Op::AddToGitignore(p) => quiet(git::add_to_gitignore(repo, p)),
            Op::PurgeAndIgnore { patterns, progress, cancel } => {
                quiet(git::purge_from_history_and_gitignore_with_progress(
                    repo,
                    patterns,
                    progress,
                    cancel,
                ))
            }
            Op::Commit { message, amend, stage_all, options, .. } => {
                if *stage_all {
                    git::stage_all(repo)?;
                }
                match options {
                    Some(opts) => text(git::commit_with_options(repo, opts)),
                    None => text(git::commit(repo, message, *amend)),
                }
            }
            Op::Sync => {
                let mut text = String::new();
                if git::status(repo)?.upstream.is_some() {
                    text = git::pull(repo)?;
                    text.push('\n');
                }
                text.push_str(&git::push(repo)?);
                Ok(Done::from(text))
            }
            Op::UndoCommit => git::undo_last_commit(repo).map(|message| Done {
                text: "Its changes are staged.".into(),
                conflicts: false,
                draft: Some(message),
            }),
            Op::Checkout(t) => quiet(git::checkout(repo, t)),
            Op::CheckoutCarry(t) => git::checkout_with_stash(repo, t).map(|o| match o {
                CheckoutOutcome::Switched => Done::default(),
                CheckoutOutcome::Reapplied => Done::from("Your changes came along.".to_owned()),
                CheckoutOutcome::Conflicts(files) => conflicted(format!(
                    "Re-applying your changes conflicted (the stash is kept):\n{}",
                    files.join("\n")
                )),
                CheckoutOutcome::Stashed(e) => {
                    Done::from(format!("Your changes are in the stash: {e}"))
                }
            }),
            Op::CreateBranch { name, start } => quiet(git::create_branch(repo, name, start)),
            Op::CreateBranchOnly { name, start } => {
                quiet(git::create_branch_only(repo, name, start))
            }
            Op::Fetch | Op::AutoFetch => text(git::fetch(repo)),
            Op::Pull => text(git::pull(repo)),
            Op::PullRebase => text(git::pull_rebase(repo)),
            Op::PullBranch { branch } => text(git::pull_branch(repo, branch)),
            Op::Push => text(git::push(repo)),
            Op::ForcePush => text(git::push_force_with_lease(repo)),
            Op::PushTags(remote) => text(git::push_tags(repo, remote)),
            Op::Publish { branch, remote } => text(git::publish_branch(repo, branch, remote)),
            Op::SetUpstream { branch, upstream } => text(match upstream {
                Some(u) => git::set_upstream(repo, branch, u),
                None => git::unset_upstream(repo, branch),
            }),
            Op::StashPush => text(git::stash_push(repo)),
            Op::StashPop => text(git::stash_pop(repo)),
            Op::StashSave(options) => git::stash_save(repo, options).and_then(|saved| match saved {
                Some(_) => Ok(Done::default()),
                None => Err("There was nothing to stash.".into()),
            }),
            Op::StashApply { index, hash } => stash(git::stash_apply(repo, *index, hash)),
            Op::StashPopAt { index, hash } => stash(git::stash_pop_at(repo, *index, hash)),
            Op::StashDrop { index, hash } => text(git::stash_drop(repo, *index, hash)),
            Op::StashRename { index, hash, message } => {
                text(git::stash_rename(repo, *index, hash, message))
            }
            Op::StashBranch { name, index, hash } => {
                text(git::stash_branch(repo, name, *index, hash))
            }
            Op::Merge { rev, options } => git::merge_with(repo, rev, options).map(|o| match o {
                MergeOutcome::UpToDate => Done::from("Already up to date.".to_owned()),
                MergeOutcome::FastForwarded => Done::from("Fast-forwarded.".to_owned()),
                MergeOutcome::Merged => Done::from("Merge commit created.".to_owned()),
                MergeOutcome::Staged => {
                    Done::from("Changes are staged; commit them to finish.".to_owned())
                }
                MergeOutcome::Conflicts(files) => conflicted(files.join("\n")),
            }),
            Op::Rebase(r) => text(git::rebase(repo, r)),
            Op::CherryPick(h) => text(git::cherry_pick(repo, h)),
            Op::Revert(h) => text(git::revert(repo, h)),
            Op::Reset(h, mode) => text(git::reset(repo, h, *mode)),
            Op::DeleteBranch { name, force } => text(git::delete_branch(repo, name, *force)),
            Op::DeleteBranches(list) => {
                let failed: Vec<String> = list
                    .iter()
                    .filter_map(|(name, force)| git::delete_branch(repo, name, *force).err())
                    .collect();
                if failed.is_empty() {
                    Ok(Done::default())
                } else {
                    Err(failed.join("\n"))
                }
            }
            Op::DeleteRemoteBranch(name) => text(git::delete_remote_branch(repo, name)),
            Op::DeleteRemoteBranches(list) => {
                let failed: Vec<String> = list
                    .iter()
                    .filter_map(|name| git::delete_remote_branch(repo, name).err())
                    .collect();
                if failed.is_empty() {
                    Ok(Done::default())
                } else {
                    Err(failed.join("\n"))
                }
            }
            Op::DeleteBranchesAndRemotes { local, remote } => {
                let mut failed: Vec<String> = local
                    .iter()
                    .filter_map(|(name, force)| git::delete_branch(repo, name, *force).err())
                    .collect();
                failed.extend(
                    remote
                        .iter()
                        .filter_map(|name| git::delete_remote_branch(repo, name).err()),
                );
                if failed.is_empty() {
                    Ok(Done::default())
                } else {
                    Err(failed.join("\n"))
                }
            }
            Op::RenameBranch { old, new } => text(git::rename_branch(repo, old, new)),
            Op::CreateTag { name, hash, message } => {
                text(git::create_tag(repo, name, hash, message))
            }
            Op::DeleteTag(name) => text(git::delete_tag(repo, name)),
            Op::Continue => text(git::continue_operation(repo)),
            Op::Skip => text(git::skip_operation(repo)),
            Op::Abort => text(git::abort_operation(repo)),
            Op::ResetConflicts => text(git::reset_conflicts(repo)),
            Op::WorktreeAdd { path, target } => text(git::add_worktree(repo, path, target)),
            Op::WorktreeRemove { path, force } => text(git::remove_worktree(repo, path, *force)),
            Op::WorktreeRemoveBulk { paths, force } => {
                let failed: Vec<String> = paths
                    .iter()
                    .filter_map(|path| git::remove_worktree(repo, path, *force).err())
                    .collect();
                if failed.is_empty() {
                    Ok(Done::default())
                } else {
                    Err(failed.join("\n"))
                }
            }
            Op::WorktreePrune => text(git::prune_worktrees(repo)),
            Op::WorktreeLock { path, reason } => text(git::lock_worktree(repo, path, reason)),
            Op::WorktreeUnlock(path) => text(git::unlock_worktree(repo, path)),
            Op::RemoteAdd { name, url } => text(git::add_remote(repo, name, url)),
            Op::RemoteRemove(name) => text(git::remove_remote(repo, name)),
            Op::RemoteEdit { old, name, url } => {
                if old != name {
                    git::rename_remote(repo, old, name)?;
                }
                match url {
                    Some(url) => text(git::set_remote_url(repo, name, url)),
                    None => Ok(Done::default()),
                }
            }
            Op::SubmoduleAdd { url, path, branch } => {
                git::submodule_add(repo, url, path, branch.as_deref())?;
                Ok(Done::default())
            }
            Op::SubmoduleInit(path) => {
                git::submodule_init(repo, path.as_deref())?;
                Ok(Done::default())
            }
            Op::SubmoduleUpdate { path, init, recursive, remote, force } => {
                git::submodule_update(repo, path.as_deref(), *init, *recursive, *remote, *force)?;
                Ok(Done::default())
            }
            Op::SubmoduleSync { path, recursive } => {
                git::submodule_sync(repo, path.as_deref(), *recursive)?;
                Ok(Done::default())
            }
            Op::SubmoduleEdit { path, url, branch, sync } => {
                if let Some(url) = url {
                    git::submodule_set_url(repo, path, url)?;
                    if *sync {
                        git::submodule_sync(repo, Some(path), true)?;
                    }
                }
                if let Some(branch) = branch {
                    git::submodule_set_branch(repo, path, branch.as_deref())?;
                }
                Ok(Done::default())
            }
            Op::SubmoduleAbsorbGitDirs(path) => {
                git::submodule_absorbgitdirs(repo, path.as_deref())?;
                Ok(Done::default())
            }
            Op::SubmoduleDeinit { path, force } => {
                git::submodule_deinit(repo, path, *force)?;
                Ok(Done::default())
            }
            Op::SubmoduleRemove(path) => {
                git::submodule_remove(repo, path)?;
                Ok(Done::default())
            }
        }
    }
}

/// Abbreviate full commit hashes, leave ref names alone.
pub fn short(rev: &str) -> &str {
    if rev.len() == 40 && rev.bytes().all(|b| b.is_ascii_hexdigit()) { &rev[..8] } else { rev }
}

/// Result of a read for one of the management pages or dialogs.
pub enum Data {
    Branches(GitResult<(Vec<BranchInfo>, Vec<Remote>)>),
    Stashes(GitResult<Vec<Stash>>),
    StashFiles(GitResult<Vec<FileChange>>),
    Search(GitResult<git::SearchResults>),
    Work(Vec<(PathBuf, GitResult<git::WorkSummary>)>),
    Worktrees(GitResult<Vec<Worktree>>),
    Remotes(GitResult<Vec<Remote>>),
    Submodules(GitResult<Vec<Submodule>>),
    RepoFiles(GitResult<Vec<String>>),
    Comparison(GitResult<Comparison>),
    CompareCommitFiles(GitResult<Vec<FileChange>>),
    MergePreview(GitResult<MergePreview>),
    AzureOverview(GitResult<RepoOverview>),
    AzurePrList(GitResult<Vec<PullRequest>>),
    AzurePrThreads { pr_id: u64, result: GitResult<Vec<PrThread>> },
    /// `None` = that count could not be loaded.
    AzurePrCommentCounts(Vec<(u64, Option<usize>)>),
    AzureWorkItems(GitResult<Vec<WorkItem>>),
    GitHubOverview(GitResult<GhRepoOverview>),
    GitHubPrList(GitResult<Vec<GhPullRequest>>),
    GitHubPrComments { pr_number: u64, result: GitResult<Vec<GhPrComment>> },
    GitHubWorkflowRuns(GitResult<Vec<GhWorkflowRun>>),
    GitHubIssues(GitResult<Vec<GhIssue>>),
}

pub enum Msg {
    Status {
        repo: PathBuf,
        result: GitResult<RepoStatus>,
        /// Merge, rebase, ... waiting for the user.
        operation: Option<&'static str>,
        /// Linked worktrees of this main working tree.
        linked: Vec<PathBuf>,
        /// Message git prepared for the commit that finishes a merge or squash.
        pending: Option<String>,
        /// Staged changes relative to `HEAD`'s parent when `amend` is active.
        amend_staged: Option<Vec<FileChange>>,
    },
    Log { generation: u64, result: GitResult<Vec<Commit>> },
    Branches { repo: PathBuf, result: GitResult<Vec<Branch>> },
    CommitInfo {
        repo: PathBuf,
        hash: String,
        files: GitResult<Vec<FileChange>>,
        message: GitResult<String>,
        signature: Option<CommitSignature>,
    },
    HeadMessage { repo: PathBuf, result: GitResult<String> },
    OpDone { repo: PathBuf, op: Op, result: GitResult<Done> },
    Loaded { generation: u64, data: Data },
    /// One repository of a "fetch all" / "pull all" finished.
    Bulk { run: u64, result: BulkResult },
    /// Clone or init finished.
    Created { dest: PathBuf, clone: bool, result: GitResult<String> },
    /// Folder chosen for a field of the open dialog.
    Browsed(PathBuf),
    /// Result of a native folder dialog.
    Picked { scan: bool, path: PathBuf },
    /// Repositories to add; `select` switches to the first one.
    Found { repos: Vec<PathBuf>, select: bool, scanned: bool, error: Option<String> },
    Tools(Vec<Tool>),
    ToolOpened(Tool, Result<(), String>),
    FileFailed(String),
    AzureRepoDetected { repo: PathBuf, azure: Option<(String, AzureRepo)> },
    AzurePrCreated(GitResult<PullRequest>),
    AzureOrgRepos(GitResult<Vec<AzureProjectRepo>>),
    AzureWorkItemLookup(GitResult<Vec<WorkItem>>),
    GitHubRepoDetected { repo: PathBuf, github: Option<(String, GitHubRepo)> },
    GitHubPrCreated(GitResult<GhPullRequest>),
    GitHubPrMerged { pr_number: u64, result: GitResult<String> },
    GitHubPrCommentPosted { pr_number: u64, result: GitResult<()> },
    GitHubCloneRepos(GitResult<Vec<GhRepoInfo>>),
    GitHubIssueLookup(GitResult<Vec<GhIssue>>),
}

/// Linked worktrees of a main working tree, read from its git folder (no process).
fn linked_worktrees(repo: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(repo.join(".git").join("worktrees")) else {
        return Vec::new();
    };
    let mut trees: Vec<PathBuf> = entries
        .flatten()
        .filter_map(|entry| {
            // "gitdir" holds the path of the worktree's .git file.
            let text = std::fs::read_to_string(entry.path().join("gitdir")).ok()?;
            let dot_git = std::path::absolute(entry.path().join(text.trim())).ok()?;
            let tree = dot_git.parent()?.to_path_buf();
            dot_git.exists().then_some(tree)
        })
        .collect();
    trees.sort();
    trees
}

/// The git folder shared by a repository and its worktrees.
fn common_dir(repo: &Path) -> PathBuf {
    let dot_git = repo.join(".git");
    let dir = std::fs::read_to_string(&dot_git)
        .ok()
        .and_then(|text| Some(repo.join(text.strip_prefix("gitdir:")?.trim())))
        .map(|own| match std::fs::read_to_string(own.join("commondir")) {
            Ok(common) => own.join(common.trim()),
            Err(_) => own,
        })
        .unwrap_or(dot_git);
    std::fs::canonicalize(&dir).unwrap_or(dir)
}

/// Run a backend call, turning a panic into an error so that a reply is always sent.
fn guard<T>(f: impl FnOnce() -> GitResult<T>) -> GitResult<T> {
    catch_unwind(AssertUnwindSafe(f)).unwrap_or_else(|_| Err("internal error in git backend".into()))
}

type Job = Box<dyn FnOnce() + Send>;

/// Fixed number of threads draining one queue.
struct Pool(Sender<Job>);

impl Pool {
    fn new(name: &str, threads: usize) -> Self {
        let (tx, rx) = mpsc::channel::<Job>();
        let rx = Arc::new(Mutex::new(rx));
        for i in 0..threads {
            let rx = rx.clone();
            std::thread::Builder::new()
                .name(format!("{name}-{i}"))
                .spawn(move || {
                    loop {
                        // The lock is released before the job runs.
                        let job = match rx.lock() {
                            Ok(rx) => rx.recv(),
                            Err(_) => return,
                        };
                        let Ok(job) = job else { return };
                        let _ = catch_unwind(AssertUnwindSafe(job));
                    }
                })
                .expect("spawn worker thread");
        }
        Pool(tx)
    }
}

#[derive(Clone)]
struct Reply {
    tx: Sender<Msg>,
    ctx: egui::Context,
}

impl Reply {
    fn send(&self, msg: Msg) {
        if self.tx.send(msg).is_ok() {
            self.ctx.request_repaint();
        }
    }
}

pub struct Jobs {
    reply: Reply,
    /// Background status of all repositories.
    status: Pool,
    /// Interactive reads for the selected repository.
    query: Pool,
    /// Short index operations, executed strictly in order.
    write: Pool,
}

impl Jobs {
    pub fn new(ctx: egui::Context) -> (Self, Receiver<Msg>) {
        let (tx, rx) = mpsc::channel();
        let threads = std::thread::available_parallelism()
            .map_or(4, |n| n.get())
            .clamp(2, 6);
        let jobs = Jobs {
            reply: Reply { tx, ctx },
            status: Pool::new("git-status", threads),
            query: Pool::new("git-query", 3),
            write: Pool::new("git-write", 1),
        };
        (jobs, rx)
    }

    fn on(&self, pool: &Pool, f: impl FnOnce() -> Msg + Send + 'static) {
        let reply = self.reply.clone();
        let _ = pool.0.send(Box::new(move || reply.send(f())));
    }

    fn spawn(&self, f: impl FnOnce(Reply) + Send + 'static) {
        let reply = self.reply.clone();
        std::thread::spawn(move || f(reply));
    }

    pub fn status(&self, repo: PathBuf, urgent: bool, amend: bool) {
        let pool = if urgent { &self.query } else { &self.status };
        self.on(pool, move || {
            let result = guard(|| git::status(&repo));
            let operation = guard(|| Ok(git::operation_in_progress(&repo))).unwrap_or(None);
            let linked = guard(|| Ok(linked_worktrees(&repo))).unwrap_or_default();
            let pending = guard(|| Ok(git::pending_commit_message(&repo))).unwrap_or(None);
            let amend_staged = if amend {
                guard(|| git::amend_staged_files(&repo)).ok()
            } else {
                None
            };
            Msg::Status { repo, result, operation, linked, pending, amend_staged }
        });
    }

    /// Read for a page or dialog. Own thread: some of these are slow on big repositories.
    pub fn load(&self, generation: u64, f: impl FnOnce() -> Data + Send + 'static) {
        self.spawn(move |reply| reply.send(Msg::Loaded { generation, data: f() }));
    }

    /// Fetch or fast-forward many repositories. Worktrees that share a git folder
    /// are handled one after another so that they do not fight over ref locks.
    pub fn bulk(&self, run: u64, repos: Vec<PathBuf>, op: BulkOp) {
        self.spawn(move |reply| {
            let mut groups: Vec<(PathBuf, Vec<PathBuf>)> = Vec::new();
            for repo in repos {
                let common = common_dir(&repo);
                match groups.iter_mut().find(|g| g.0 == common) {
                    Some(group) => group.1.push(repo),
                    None => groups.push((common, vec![repo])),
                }
            }
            let rounds = groups.iter().map(|g| g.1.len()).max().unwrap_or(0);
            let reply = Mutex::new(reply);
            for round in 0..rounds {
                let batch: Vec<PathBuf> =
                    groups.iter().filter_map(|g| g.1.get(round).cloned()).collect();
                git::bulk(&batch, op, |result| {
                    if let Ok(reply) = reply.lock() {
                        reply.send(Msg::Bulk { run, result });
                    }
                });
            }
        });
    }

    pub fn clone_repo(&self, url: String, dest: PathBuf, recurse_submodules: bool) {
        self.spawn(move |reply| {
            let result = guard(|| git::clone_repo(&url, &dest, recurse_submodules));
            reply.send(Msg::Created { dest, clone: true, result });
        });
    }

    pub fn init_repo(&self, dest: PathBuf) {
        self.spawn(move |reply| {
            let result = guard(|| git::init_repo(&dest));
            reply.send(Msg::Created { dest, clone: false, result });
        });
    }

    /// Native folder picker for a dialog field.
    pub fn browse(&self, dialog: rfd::FileDialog) {
        self.spawn(move |reply| {
            if let Some(path) = dialog.pick_folder() {
                reply.send(Msg::Browsed(path));
            }
        });
    }

    pub fn log(&self, repo: PathBuf, opts: LogOptions, generation: u64) {
        self.on(&self.query, move || Msg::Log {
            generation,
            result: guard(|| git::log(&repo, &opts)),
        });
    }

    pub fn branches(&self, repo: PathBuf) {
        self.on(&self.query, move || {
            let result = guard(|| git::branches(&repo));
            Msg::Branches { repo, result }
        });
    }

    pub fn commit_info(&self, repo: PathBuf, hash: String) {
        self.on(&self.query, move || {
            let files = guard(|| git::commit_files(&repo, &hash));
            let message = guard(|| git::commit_message(&repo, &hash));
            let signature = guard(|| git::commit_signature(&repo, &hash)).ok();
            Msg::CommitInfo { repo, hash, files, message, signature }
        });
    }

    pub fn head_message(&self, repo: PathBuf, head: String) {
        self.on(&self.query, move || {
            let result = guard(|| git::commit_message(&repo, &head));
            Msg::HeadMessage { repo, result }
        });
    }

    pub fn detect_azure_repo(&self, repo: PathBuf, custom_hosts: Vec<String>) {
        self.on(&self.query, move || {
            let remotes = git::remote_list(&repo).unwrap_or_default();
            let detected = azure::detect_repo(
                remotes.iter().map(|r| (r.name.as_str(), r.fetch_url.as_str())),
                &custom_hosts,
            );
            Msg::AzureRepoDetected { repo, azure: detected }
        });
    }

    pub fn create_azure_pr(&self, az: AzureRepo, req: CreatePrRequest) {
        self.spawn(move |reply| {
            let result = guard(|| {
                let auth = azure::auth::resolve(&az);
                azure::api::create_pull_request(&az, &auth, &req)
            });
            reply.send(Msg::AzurePrCreated(result));
        });
    }

    pub fn list_azure_org_repos(&self, base_url: String) {
        self.spawn(move |reply| {
            let result = guard(|| {
                // Parse host & org from org URL like https://dev.azure.com/myorg
                let trimmed = base_url.trim().trim_end_matches('/');
                let rest = trimmed
                    .strip_prefix("https://")
                    .or_else(|| trimmed.strip_prefix("http://"))
                    .unwrap_or(trimmed);
                let (host, org) = if let Some((h, o)) = rest.split_once('/') {
                    (h.to_string(), o.split('/').next().unwrap_or("").to_string())
                } else {
                    (rest.to_string(), rest.split('.').next().unwrap_or("").to_string())
                };
                let dummy = AzureRepo {
                    base_url: trimmed.to_string(),
                    host,
                    org,
                    project: String::new(),
                    repo: String::new(),
                    is_cloud: trimmed.contains("dev.azure.com") || trimmed.contains("visualstudio.com"),
                };
                let auth = azure::auth::resolve(&dummy);
                azure::api::list_org_repos(trimmed, &auth)
            });
            reply.send(Msg::AzureOrgRepos(result));
        });
    }

    pub fn lookup_azure_work_items(&self, az: AzureRepo, ids: Vec<u64>) {
        self.spawn(move |reply| {
            let result = guard(|| {
                let auth = azure::auth::resolve(&az);
                azure::api::get_work_items(&az, &auth, &ids)
            });
            reply.send(Msg::AzureWorkItemLookup(result));
        });
    }

    pub fn detect_github_repo(&self, repo: PathBuf, custom_hosts: Vec<String>) {
        self.on(&self.query, move || {
            let detected = github::detect_repo(&repo, &custom_hosts);
            Msg::GitHubRepoDetected { repo, github: detected }
        });
    }

    pub fn create_github_pr(&self, gh: GitHubRepo, req: GhCreatePrRequest) {
        self.spawn(move |reply| {
            let result = guard(|| {
                let auth = github::auth::resolve(&gh);
                github::api::create_pull_request(&gh, &auth, &req)
            });
            reply.send(Msg::GitHubPrCreated(result));
        });
    }

    pub fn merge_github_pr(&self, gh: GitHubRepo, pr_number: u64, method: GhMergeMethod) {
        self.spawn(move |reply| {
            let result = guard(|| {
                let auth = github::auth::resolve(&gh);
                github::api::merge_pull_request(&gh, &auth, pr_number, method)
            });
            reply.send(Msg::GitHubPrMerged { pr_number, result });
        });
    }

    pub fn post_github_pr_comment(&self, gh: GitHubRepo, pr_number: u64, body: String) {
        self.spawn(move |reply| {
            let result = guard(|| {
                let auth = github::auth::resolve(&gh);
                github::api::post_pr_comment(&gh, &auth, pr_number, &body)
            });
            reply.send(Msg::GitHubPrCommentPosted { pr_number, result });
        });
    }

    pub fn list_github_repos(&self, host: String, owner: String) {
        self.spawn(move |reply| {
            let result = guard(|| {
                let h = if host.trim().is_empty() { "github.com" } else { host.trim() };
                let auth = github::auth::resolve_for_host(h);
                github::api::list_repos_for_clone(h, &owner, &auth)
            });
            reply.send(Msg::GitHubCloneRepos(result));
        });
    }

    pub fn lookup_github_issues(&self, gh: GitHubRepo, ids: Vec<u64>) {
        self.spawn(move |reply| {
            let result = guard(|| {
                let auth = github::auth::resolve(&gh);
                let mut found = Vec::new();
                for id in ids.into_iter().take(6) {
                    if let Ok(issue) = github::api::get_issue(&gh, &auth, id) {
                        found.push(issue);
                    }
                }
                Ok(found)
            });
            reply.send(Msg::GitHubIssueLookup(result));
        });
    }

    /// Short operations run in submission order; long ones get a thread of their own,
    /// so nothing ever queues behind the network.
    pub fn op(&self, repo: PathBuf, op: Op) {
        let long = op.is_long();
        let run = move || {
            let result = guard(|| op.run(&repo));
            Msg::OpDone { repo, op, result }
        };
        if long {
            self.spawn(move |reply| reply.send(run()));
        } else {
            self.on(&self.write, run);
        }
    }

    /// Native folder picker, off the UI thread.
    pub fn pick_folder(&self, dialog: rfd::FileDialog, scan: bool) {
        self.spawn(move |reply| {
            if let Some(path) = dialog.pick_folder() {
                reply.send(Msg::Picked { scan, path });
            }
        });
    }

    /// Validate one path as a repository; with `walk_up` a subfolder of a repo is accepted.
    pub fn add_repo(&self, path: PathBuf, walk_up: bool) {
        self.spawn(move |reply| {
            let path = std::path::absolute(&path).unwrap_or(path);
            let found = path
                .ancestors()
                .take(if walk_up { usize::MAX } else { 1 })
                .find(|p| guard(|| Ok(git::is_repo(p))).unwrap_or(false))
                .map(Path::to_path_buf);
            let error = found.is_none().then(|| {
                format!(
                    "{} is not a git repository. Use \"Scan folder\" to search inside it.",
                    path.display()
                )
            });
            reply.send(Msg::Found {
                repos: found.into_iter().collect(),
                select: true,
                scanned: false,
                error,
            });
        });
    }

    pub fn scan(&self, root: PathBuf) {
        self.spawn(move |reply| {
            let (repos, error) = match guard(|| Ok(git::discover_repos(&root, 5))) {
                Ok(r) => (r, None),
                Err(e) => (Vec::new(), Some(e)),
            };
            reply.send(Msg::Found { repos, select: false, scanned: true, error });
        });
    }

    /// Add a repository (walking up from subfolders) or scan a parent folder for repositories.
    pub fn add_or_scan(&self, path: PathBuf) {
        self.spawn(move |reply| {
            let path = std::path::absolute(&path).unwrap_or(path);
            if let Some(repo) = path
                .ancestors()
                .find(|p| guard(|| Ok(git::is_repo(p))).unwrap_or(false))
                .map(Path::to_path_buf)
            {
                reply.send(Msg::Found {
                    repos: vec![repo],
                    select: true,
                    scanned: false,
                    error: None,
                });
                return;
            }
            if path.is_dir() {
                let (repos, error) = match guard(|| Ok(git::discover_repos(&path, 5))) {
                    Ok(r) => (r, None),
                    Err(e) => (Vec::new(), Some(e)),
                };
                reply.send(Msg::Found {
                    repos,
                    select: true,
                    scanned: true,
                    error,
                });
            } else {
                reply.send(Msg::Found {
                    repos: Vec::new(),
                    select: false,
                    scanned: false,
                    error: Some(format!("{} is not a git repository or folder.", path.display())),
                });
            }
        });
    }

    pub fn tools(&self) {
        self.spawn(|reply| {
            let tools = catch_unwind(crate::launcher::available).unwrap_or_default();
            reply.send(Msg::Tools(tools));
        });
    }

    pub fn open_file(&self, file: PathBuf) {
        self.spawn(move |reply| {
            if let Err(e) = guard(|| crate::launcher::open_file(&file)) {
                reply.send(Msg::FileFailed(e));
            }
        });
    }

    pub fn reveal_in_explorer(&self, path: PathBuf) {
        self.spawn(move |reply| {
            if let Err(e) = guard(|| crate::launcher::reveal_in_explorer(&path)) {
                reply.send(Msg::FileFailed(e));
            }
        });
    }

    pub fn open_tool(&self, tool: Tool, repo: PathBuf) {
        self.spawn(move |reply| {
            let result = guard(|| crate::launcher::open(tool, &repo));
            reply.send(Msg::ToolOpened(tool, result));
        });
    }

    pub fn open_path_in_tool(&self, tool: Tool, path: PathBuf) {
        self.spawn(move |reply| {
            let result = guard(|| crate::launcher::open_path(tool, &path));
            reply.send(Msg::ToolOpened(tool, result));
        });
    }
}
