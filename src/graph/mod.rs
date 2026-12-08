//! Commit graph: lane layout + virtualized table (Graph | Description | Date | Author | Commit).
mod layout;
mod view;

pub use view::GraphView;

use crate::model::ResetMode;

/// What the user asked for. Destructive ones (delete, reset) are not confirmed here.
#[derive(Clone, Debug)]
pub enum GraphAction {
    SelectCommit(String),
    SelectUncommitted,
    Checkout(String),
    /// Argument: start commit hash.
    CreateBranchAt(String),
    LoadMore,
    /// Merge a branch name or commit hash into the current branch.
    Merge(String),
    /// Rebase the current branch onto a branch name or commit hash.
    Rebase(String),
    CherryPick(String),
    Revert(String),
    /// Reset the current branch to a commit hash.
    Reset(String, ResetMode),
    DeleteBranch(String),
    /// Full remote branch name, e.g. "origin/topic".
    DeleteRemoteBranch(String),
    RenameBranch(String),
    /// Argument: commit hash.
    CreateTag(String),
    DeleteTag(String),
    /// Stash the uncommitted changes.
    Stash,
    /// Interactive rebase of everything after this base commit (the clicked commit included).
    InteractiveRebase(String),
    /// Compare a commit with the current branch.
    Compare(String),
    /// Open commit on Azure DevOps in the default browser.
    OpenCommitOnAzure(String),
    /// Copy Azure DevOps commit URL to clipboard.
    CopyAzureCommitLink(String),
    /// Open commit on GitHub in the default browser.
    OpenCommitOnGitHub(String),
    /// Copy GitHub commit URL to clipboard.
    CopyGitHubCommitLink(String),
}
