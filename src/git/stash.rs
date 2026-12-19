//! The stash list. Entries are addressed by index *and* hash, because an agent
//! working in the same repository can push a stash at any time.
// Not all of it is wired into the UI yet.
#![allow(dead_code)]

use super::cmd::{read, write};
use super::*;

#[derive(Clone, Debug)]
pub struct Stash {
    /// N of `stash@{N}`.
    pub index: usize,
    pub hash: String,
    /// Branch it was made on.
    pub branch: Option<String>,
    pub message: String,
    pub timestamp: i64,
    pub date: String,
}

pub fn stashes(repo: &Path) -> GitResult<Vec<Stash>> {
    let out = read(repo, &["stash", "list", "-z", "--no-show-signature", DATE_FORMAT])
        .args(&["--format=%H%x00%ct%x00%cd%x00%gs"])
        .run()?;
    let text = out.text();
    let fields: Vec<&str> = text.split('\0').collect();
    Ok(fields
        .chunks_exact(4)
        .enumerate()
        .map(|(index, f)| {
            // "WIP on main: 1a2b3c4 subject" or "On main: message"
            let (branch, message) = f[3]
                .strip_prefix("WIP on ")
                .or_else(|| f[3].strip_prefix("On "))
                .and_then(|rest| rest.split_once(": "))
                .map_or((None, f[3]), |(b, m)| (Some(b), m));
            Stash {
                index,
                hash: f[0].to_string(),
                branch: branch.filter(|b| *b != "(no branch)").map(str::to_string),
                message: message.to_string(),
                timestamp: f[1].parse().unwrap_or(0),
                date: f[2].trim_start_matches('0').to_string(),
            }
        })
        .collect())
}

#[derive(Clone, Debug, Default)]
pub struct StashOptions {
    /// Empty = git's default message.
    pub message: String,
    pub include_untracked: bool,
    /// Leave staged changes in place.
    pub keep_index: bool,
    /// Only these files; empty = everything. Untracked ones need
    /// `include_untracked`.
    pub paths: Vec<String>,
    /// Save a snapshot and re-apply it, so the working tree stays as it was.
    pub keep_working_tree: bool,
}

fn top_hash(repo: &Path) -> GitResult<Option<String>> {
    let out = read(repo, &["rev-parse", "--verify", "--quiet", "refs/stash"]).output()?;
    Ok((out.code == 0).then(|| out.text().trim().to_string()))
}

/// Returns the new stash's hash, or None when there was nothing to save.
pub fn stash_save(repo: &Path, options: &StashOptions) -> GitResult<Option<String>> {
    let before = top_hash(repo)?;
    let mut args = vec!["stash", "push"];
    if options.include_untracked {
        args.push("--include-untracked");
    }
    if options.keep_index {
        args.push("--keep-index");
    }
    if !options.message.is_empty() {
        args.extend(["-m", options.message.as_str()]);
    }
    if options.paths.is_empty() {
        write(repo, &args).run()?;
    } else {
        with_paths(repo, &args, &options.paths)?;
    }
    let saved = top_hash(repo)?.filter(|h| Some(h) != before.as_ref());
    if options.keep_working_tree
        && let Some(hash) = &saved
        && !matches!(apply_hash(repo, hash), Ok(StashOutcome::Applied))
    {
        return Err("The changes were stashed, but could not be restored in the working tree. \
                    Apply the stash to get them back."
            .into());
    }
    Ok(saved)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StashOutcome {
    Applied,
    /// Applied with conflicts; the stash is kept.
    Conflicts(Vec<String>),
}

fn apply_hash(repo: &Path, hash: &str) -> GitResult<StashOutcome> {
    check_name(hash)?;
    // Restore the staged / unstaged split if possible. git changes nothing when
    // it cannot restore the index, so trying again without is safe.
    let mut out = write(repo, &["stash", "apply", "--index", hash]).output()?;
    if out.code != 0 {
        let message = out.message();
        if message.contains("without --index") || message.contains("conflicts in index") {
            out = write(repo, &["stash", "apply", hash]).output()?;
        }
    }
    if out.code == 0 {
        return Ok(StashOutcome::Applied);
    }
    let conflicts = conflicted_paths(repo)?;
    if conflicts.is_empty() { Err(out.message()) } else { Ok(StashOutcome::Conflicts(conflicts)) }
}

/// `stash@{index}`, only if it still is the stash the user saw.
fn verified(repo: &Path, index: usize, hash: &str) -> GitResult<String> {
    let name = format!("stash@{{{index}}}");
    let out = read(repo, &["rev-parse", "--verify", "--quiet", &name]).output()?;
    if out.code != 0 || out.text().trim() != hash {
        return Err("The stash list has changed in the meantime. Refresh and try again.".into());
    }
    Ok(name)
}

pub fn stash_apply(repo: &Path, index: usize, hash: &str) -> GitResult<StashOutcome> {
    verified(repo, index, hash)?;
    apply_hash(repo, hash)
}

/// Apply and, only if that was clean, drop.
pub fn stash_pop_at(repo: &Path, index: usize, hash: &str) -> GitResult<StashOutcome> {
    verified(repo, index, hash)?;
    stash_pop_hash(repo, hash)
}

pub(super) fn stash_pop_hash(repo: &Path, hash: &str) -> GitResult<StashOutcome> {
    let outcome = apply_hash(repo, hash)?;
    if outcome == StashOutcome::Applied {
        // Look the position up again: other stashes may have been pushed.
        if let Some(s) = stashes(repo)?.into_iter().find(|s| s.hash == hash) {
            stash_drop(repo, s.index, hash)?;
        }
    }
    Ok(outcome)
}

pub fn stash_drop(repo: &Path, index: usize, hash: &str) -> GitResult<String> {
    let name = verified(repo, index, hash)?;
    Ok(write(repo, &["stash", "drop", &name]).run()?.message())
}

/// Give a stash a new message. git cannot edit one, so the same commit is
/// stored again under the new message and the old entry is dropped. The stash
/// ends up on top of the list.
pub fn stash_rename(repo: &Path, index: usize, hash: &str, message: &str) -> GitResult<String> {
    let message = message.trim();
    if message.is_empty() || message.contains(['\n', '\r']) {
        return Err("The stash message must be a single non-empty line.".into());
    }
    verified(repo, index, hash)?;
    let branch = stashes(repo)?
        .into_iter()
        .find(|s| s.hash == hash)
        .and_then(|s| s.branch)
        .unwrap_or_else(|| "(no branch)".to_string());
    // Same shape as git's own "On <branch>: <message>", so the list keeps the branch.
    let full = format!("On {branch}: {message}");
    write(repo, &["stash", "store", "-m", &full, hash]).run()?;
    // The new entry is on top, which moved the old one down by one.
    let old = verified(repo, index + 1, hash)?;
    write(repo, &["stash", "drop", &old]).run()?;
    Ok(String::new())
}

/// Create a branch where the stash was made and pop the stash there.
pub fn stash_branch(repo: &Path, name: &str, index: usize, hash: &str) -> GitResult<String> {
    check_name(name)?;
    let stash = verified(repo, index, hash)?;
    Ok(write(repo, &["stash", "branch", name, &stash]).run()?.message())
}

/// The commit holding a stash's untracked files, if it has any.
fn untracked_commit(repo: &Path, hash: &str) -> GitResult<Option<String>> {
    let spec = format!("{hash}^3");
    let out = read(repo, &["rev-parse", "--verify", "--quiet", &spec]).output()?;
    Ok((out.code == 0).then(|| out.text().trim().to_string()))
}

/// Files in a stash; untracked ones have [`ChangeKind::Untracked`].
pub fn stash_files(repo: &Path, hash: &str) -> GitResult<Vec<FileChange>> {
    check_name(hash)?;
    let mut files = diff_names(repo, &format!("{hash}^1"), hash)?;
    if let Some(commit) = untracked_commit(repo, hash)? {
        let out = read(repo, &["ls-tree", "-r", "-z", "--name-only", &commit]).run()?;
        files.extend(out.text().split('\0').filter(|p| !p.is_empty()).map(|p| FileChange {
            path: p.to_string(),
            old_path: None,
            kind: ChangeKind::Untracked,
        }));
    }
    Ok(files)
}

pub fn stash_diff(repo: &Path, hash: &str, change: &FileChange) -> GitResult<String> {
    check_name(hash)?;
    if change.kind == ChangeKind::Untracked
        && let Some(commit) = untracked_commit(repo, hash)?
    {
        return commit_diff(repo, &commit, &change.path);
    }
    diff_revs(repo, &format!("{hash}^1"), hash, change)
}
