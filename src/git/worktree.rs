//! Linked working trees.
// Not all of it is wired into the UI yet.
#![allow(dead_code)]

use super::cmd::{read, write};
use super::*;

#[derive(Clone, Debug, Default)]
pub struct Worktree {
    pub path: PathBuf,
    /// Empty before the first commit.
    pub head: String,
    /// None when detached or bare.
    pub branch: Option<String>,
    pub detached: bool,
    pub bare: bool,
    /// The original clone; it cannot be removed.
    pub is_main: bool,
    /// The worktree that was asked about.
    pub is_current: bool,
    /// Lock reason (may be empty) when locked.
    pub locked: Option<String>,
    /// Why git considers it stale (folder gone).
    pub prunable: Option<String>,
    /// Number of changed files; None if it could not be read.
    pub dirty: Option<usize>,
}

pub fn worktrees(repo: &Path) -> GitResult<Vec<Worktree>> {
    let out = read(repo, &["worktree", "list", "--porcelain", "-z"]).run()?;
    let mut list = parse_list(&out.text());
    let current = std::fs::canonicalize(repo).ok();
    // One status per tree, in parallel.
    std::thread::scope(|scope| {
        for tree in &mut list {
            let current = &current;
            scope.spawn(move || {
                tree.is_current =
                    current.is_some() && std::fs::canonicalize(&tree.path).ok() == *current;
                if !tree.bare && tree.path.is_dir() {
                    tree.dirty = status(&tree.path).ok().map(|s| {
                        let mut paths: Vec<_> =
                            s.staged.iter().chain(&s.unstaged).map(|c| &c.path).collect();
                        paths.sort();
                        paths.dedup();
                        paths.len()
                    });
                }
            });
        }
    });
    Ok(list)
}

/// Records are NUL terminated lines, separated by an empty one.
fn parse_list(data: &str) -> Vec<Worktree> {
    let mut list: Vec<Worktree> = Vec::new();
    for line in data.split('\0') {
        let (key, value) = line.split_once(' ').unwrap_or((line, ""));
        if key == "worktree" {
            let path = std::path::absolute(value).unwrap_or_else(|_| value.into());
            list.push(Worktree { path, is_main: list.is_empty(), ..Default::default() });
            continue;
        }
        let Some(tree) = list.last_mut() else { continue };
        match key {
            "HEAD" if value.chars().any(|c| c != '0') => tree.head = value.to_string(),
            "branch" => {
                tree.branch = Some(value.strip_prefix("refs/heads/").unwrap_or(value).to_string())
            }
            "detached" => tree.detached = true,
            "bare" => tree.bare = true,
            "locked" => tree.locked = Some(value.to_string()),
            "prunable" => tree.prunable = Some(value.to_string()),
            _ => {}
        }
    }
    list
}

#[derive(Clone, Debug)]
pub enum WorktreeTarget {
    /// A local branch, or a remote one (a local tracking branch is created).
    Branch(String),
    /// Create a branch at `start` (empty = HEAD).
    NewBranch { name: String, start: String },
    /// Detached at a tag or commit.
    Detached(String),
}

fn path_arg(path: &Path) -> GitResult<&str> {
    path.to_str()
        .filter(|p| !p.is_empty())
        .ok_or_else(|| format!("Invalid folder: {}", path.display()))
}

/// Create a worktree in `path` (relative paths are relative to `repo`).
pub fn add_worktree(repo: &Path, path: &Path, target: &WorktreeTarget) -> GitResult<String> {
    let path = path_arg(path)?;
    let git = write(repo, &["worktree", "add"]);
    let git = match target {
        WorktreeTarget::Branch(branch) => {
            check_name(branch)?;
            let remote_ref = format!("refs/remotes/{branch}");
            if !ref_exists(repo, &format!("refs/heads/{branch}"))? && ref_exists(repo, &remote_ref)? {
                let local = local_name(repo, branch)?;
                if ref_exists(repo, &format!("refs/heads/{local}"))? {
                    git.args(&["--", path, &local])
                } else {
                    git.args(&["--track", "-b", &local, "--", path, &remote_ref])
                }
            } else {
                git.args(&["--", path, branch])
            }
        }
        WorktreeTarget::NewBranch { name, start } => {
            check_name(name)?;
            let start = if start.is_empty() { "HEAD" } else { start };
            check_name(start)?;
            git.args(&["--no-track", "-b", name, "--", path, start])
        }
        WorktreeTarget::Detached(rev) => {
            check_name(rev)?;
            git.args(&["--detach", "--", path, rev])
        }
    };
    Ok(git.run()?.message())
}

/// `force` removes it even with uncommitted changes. A locked worktree has to
/// be unlocked first.
pub fn remove_worktree(repo: &Path, path: &Path, force: bool) -> GitResult<String> {
    let mut git = write(repo, &["worktree", "remove"]);
    if force {
        git = git.args(&["--force"]);
    }
    Ok(git.args(&["--", path_arg(path)?]).run()?.message())
}

/// Forget worktrees whose folders are gone.
pub fn prune_worktrees(repo: &Path) -> GitResult<String> {
    Ok(write(repo, &["worktree", "prune", "--verbose"]).run()?.message())
}

pub fn lock_worktree(repo: &Path, path: &Path, reason: &str) -> GitResult<String> {
    let mut git = write(repo, &["worktree", "lock"]);
    if !reason.is_empty() {
        git = git.args(&["--reason", reason]);
    }
    Ok(git.args(&["--", path_arg(path)?]).run()?.message())
}

pub fn unlock_worktree(repo: &Path, path: &Path) -> GitResult<String> {
    Ok(write(repo, &["worktree", "unlock", "--", path_arg(path)?]).run()?.message())
}
