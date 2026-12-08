//! Branch details, tracking, safe switching and comparing two refs.
// Not all of it is wired into the UI yet.
#![allow(dead_code)]

use super::cmd::{read, write};
use super::*;

#[derive(Clone, Debug)]
pub struct BranchInfo {
    /// "main", or "origin/main" for a remote branch.
    pub name: String,
    pub is_remote: bool,
    pub is_current: bool,
    pub hash: String,
    /// e.g. "origin/main".
    pub upstream: Option<String>,
    /// Compared with the upstream.
    pub ahead: u32,
    pub behind: u32,
    /// An upstream is configured but no longer exists.
    pub gone: bool,
    /// Everything on this branch is already contained in HEAD.
    pub merged: bool,
    /// Commits this branch has that HEAD lacks, and the other way round.
    pub head_ahead: u32,
    pub head_behind: u32,
    /// Folder of the worktree that has this branch checked out.
    pub worktree: Option<PathBuf>,
    /// Last commit.
    pub timestamp: i64,
    pub date: String,
    pub author: String,
    pub subject: String,
}

pub fn branch_details(repo: &Path) -> GitResult<Vec<BranchInfo>> {
    // %(ahead-behind) needs git 2.41 and a valid HEAD; go without otherwise.
    match for_each_branch(repo, "%(ahead-behind:HEAD)") {
        Ok(list) => Ok(list),
        Err(_) => for_each_branch(repo, ""),
    }
}

fn for_each_branch(repo: &Path, ahead_behind: &str) -> GitResult<Vec<BranchInfo>> {
    let format = format!(
        "--format=%(HEAD)%00%(refname)%00%(symref)%00%(objectname)%00%(upstream:short)%00\
         %(upstream:track,nobracket)%00%(committerdate:unix)%00\
         %(committerdate:format-local:%d %b %Y %H:%M)%00%(authorname)%00%(contents:subject)%00\
         %(worktreepath)%00{ahead_behind}"
    );
    let out = read(repo, &["for-each-ref", &format, "refs/heads", "refs/remotes"]).run()?;
    Ok(out.text().lines().filter_map(parse_branch).collect())
}

fn parse_branch(line: &str) -> Option<BranchInfo> {
    let f: Vec<&str> = line.split('\0').collect();
    if f.len() < 12 || !f[2].is_empty() {
        return None; // symref such as origin/HEAD
    }
    let (name, is_remote) = match f[1].strip_prefix("refs/heads/") {
        Some(n) => (n, false),
        None => (f[1].strip_prefix("refs/remotes/")?, true),
    };
    let (mut ahead, mut behind) = (0, 0);
    for part in f[5].split(", ") {
        if let Some(n) = part.strip_prefix("ahead ") {
            ahead = n.parse().unwrap_or(0);
        } else if let Some(n) = part.strip_prefix("behind ") {
            behind = n.parse().unwrap_or(0);
        }
    }
    let counts = f[11].split_once(' ');
    let head_ahead = counts.and_then(|(a, _)| a.parse().ok()).unwrap_or(0);
    let head_behind = counts.and_then(|(_, b)| b.parse().ok()).unwrap_or(0);
    Some(BranchInfo {
        name: name.to_string(),
        is_remote,
        is_current: f[0] == "*",
        hash: f[3].to_string(),
        upstream: Some(f[4].to_string()).filter(|u| !u.is_empty()),
        ahead,
        behind,
        gone: f[5] == "gone",
        merged: counts.is_some() && head_ahead == 0,
        head_ahead,
        head_behind,
        worktree: Some(f[10]).filter(|p| !p.is_empty()).map(PathBuf::from),
        timestamp: f[6].parse().unwrap_or(0),
        date: f[7].trim_start_matches('0').to_string(),
        author: f[8].to_string(),
        subject: f[9].to_string(),
    })
}

/// Like [`create_branch`] but stays on the current branch.
pub fn create_branch_only(repo: &Path, name: &str, start: &str) -> GitResult<()> {
    check_name(name)?;
    let start = if start.is_empty() { "HEAD" } else { start };
    check_name(start)?;
    let track = start.ends_with(&format!("/{name}"))
        && ref_exists(repo, &format!("refs/remotes/{start}"))?;
    let track = if track { "--track" } else { "--no-track" };
    write(repo, &["branch", track, name, start]).run()?;
    Ok(())
}

pub fn set_upstream(repo: &Path, branch: &str, upstream: &str) -> GitResult<String> {
    check_name(branch)?;
    check_name(upstream)?;
    let option = format!("--set-upstream-to={upstream}");
    Ok(write(repo, &["branch", &option, branch]).run()?.message())
}

pub fn unset_upstream(repo: &Path, branch: &str) -> GitResult<String> {
    check_name(branch)?;
    Ok(write(repo, &["branch", "--unset-upstream", branch]).run()?.message())
}

/// Push a local branch (not necessarily the current one) to `remote` under the
/// same name and track it.
pub fn publish_branch(repo: &Path, branch: &str, remote: &str) -> GitResult<String> {
    check_name(branch)?;
    check_name(remote)?;
    let refspec = format!("refs/heads/{branch}:refs/heads/{branch}");
    Ok(write(repo, &["push", "--progress", "--set-upstream", remote, &refspec])
        .network()
        .run()?
        .message())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CheckoutOutcome {
    /// There was nothing to stash.
    Switched,
    /// Switched, and the uncommitted changes were re-applied.
    Reapplied,
    /// Switched; re-applying conflicted. The stash is kept.
    Conflicts(Vec<String>),
    /// Switched, but the changes could not be re-applied; they are in the stash.
    Stashed(String),
}

/// Switch even when uncommitted changes are in the way: stash them (untracked
/// files too), switch, and re-apply. If switching fails nothing changes.
pub fn checkout_with_stash(repo: &Path, target: &str) -> GitResult<CheckoutOutcome> {
    check_name(target)?;
    let message = format!("NightGit: changes carried to {target}");
    let options = StashOptions { message, include_untracked: true, ..Default::default() };
    // `None` when there is nothing to save: then no older stash must be popped.
    let Some(hash) = stash_save(repo, &options)? else {
        checkout(repo, target)?;
        return Ok(CheckoutOutcome::Switched);
    };
    if let Err(error) = checkout(repo, target) {
        return match stash_pop_hash(repo, &hash) {
            Ok(StashOutcome::Applied) => Err(error),
            _ => Err(format!("{error}\nYour changes are saved in the stash.")),
        };
    }
    Ok(match stash_pop_hash(repo, &hash) {
        Ok(StashOutcome::Applied) => CheckoutOutcome::Reapplied,
        Ok(StashOutcome::Conflicts(files)) => CheckoutOutcome::Conflicts(files),
        Err(e) => CheckoutOutcome::Stashed(e),
    })
}

#[derive(Clone, Debug)]
pub struct Comparison {
    /// None for unrelated histories.
    pub merge_base: Option<String>,
    /// Commits only in `left`, newest first (at most 500).
    pub only_left: Vec<Commit>,
    pub only_right: Vec<Commit>,
    /// Changes from the comparison base to `right`.
    pub files: Vec<FileChange>,
}

const COMPARE_LIMIT: &str = "--max-count=500";

fn commits_between(repo: &Path, from: &str, to: &str) -> GitResult<Vec<Commit>> {
    let range = format!("{from}..{to}");
    let out = read(repo, &["log", "-z", "--date-order", "--decorate=full", "--no-show-signature"])
        .args(&["--encoding=UTF-8", DATE_FORMAT, parse::LOG_FORMAT, COMPARE_LIMIT, &range, "--"])
        .run()?;
    Ok(parse::log(&out.text(), true))
}

pub(super) fn merge_base(repo: &Path, a: &str, b: &str) -> GitResult<Option<String>> {
    let out = read(repo, &["merge-base", a, b]).output()?;
    Ok((out.code == 0).then(|| out.text().trim().to_string()))
}

/// The revision to diff `right` against.
fn compare_base(repo: &Path, left: &str, right: &str, from_merge_base: bool) -> GitResult<String> {
    let base = if from_merge_base { merge_base(repo, left, right)? } else { None };
    Ok(base.unwrap_or_else(|| left.to_string()))
}

/// With `from_merge_base` the files are what `right` changed since the two
/// diverged (like a pull request), otherwise the plain difference.
pub fn compare(
    repo: &Path,
    left: &str,
    right: &str,
    from_merge_base: bool,
) -> GitResult<Comparison> {
    check_name(left)?;
    check_name(right)?;
    let base = compare_base(repo, left, right, from_merge_base)?;
    Ok(Comparison {
        merge_base: merge_base(repo, left, right)?,
        only_left: commits_between(repo, right, left)?,
        only_right: commits_between(repo, left, right)?,
        files: diff_names(repo, &base, right)?,
    })
}

pub(super) fn diff_names(repo: &Path, from: &str, to: &str) -> GitResult<Vec<FileChange>> {
    let out = read(repo, &["diff", "--name-status", "-z", "--find-renames", from, to, "--"]).run()?;
    Ok(parse::name_status(&out.text()))
}

/// Diff of one file of [`compare`]; pass the same arguments.
pub fn compare_diff(
    repo: &Path,
    left: &str,
    right: &str,
    from_merge_base: bool,
    change: &FileChange,
) -> GitResult<String> {
    check_name(left)?;
    check_name(right)?;
    let base = compare_base(repo, left, right, from_merge_base)?;
    diff_revs(repo, &base, right, change)
}

pub fn diff_revs_opts(
    repo: &Path,
    from: &str,
    to: &str,
    change: &FileChange,
    ignore_whitespace: bool,
) -> GitResult<String> {
    let mut git = read(repo, &["--literal-pathspecs", "diff"]).args(&DIFF_FLAGS);
    if ignore_whitespace {
        git = git.args(&["-w"]);
    }
    git = git.args(&[from, to, "--"]);
    if let Some(old) = &change.old_path {
        git = git.args(&[old]);
    }
    Ok(git.args(&[&change.path]).run()?.text())
}

pub(super) fn diff_revs(
    repo: &Path,
    from: &str,
    to: &str,
    change: &FileChange,
) -> GitResult<String> {
    diff_revs_opts(repo, from, to, change, false)
}
