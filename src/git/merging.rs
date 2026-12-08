//! Merging with options, conflict preview and continuing stopped operations.
// Not all of it is wired into the UI yet.
#![allow(dead_code)]

use super::cmd::{read, write};
use super::*;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MergeMode {
    /// Fast-forward when possible (git's own configuration applies).
    #[default]
    Default,
    FastForwardOnly,
    /// Always create a merge commit.
    NoFastForward,
    /// Stage the combined changes without recording a merge.
    Squash,
}

#[derive(Clone, Debug, Default)]
pub struct MergeOptions {
    pub mode: MergeMode,
    /// Stop before creating the merge commit.
    pub no_commit: bool,
    /// Message of the merge commit; None = git's default.
    pub message: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MergeOutcome {
    UpToDate,
    FastForwarded,
    /// A merge commit was created.
    Merged,
    /// Changes are staged and wait for a commit (squash / no-commit).
    Staged,
    Conflicts(Vec<String>),
}

fn rev_hash(repo: &Path, rev: &str) -> GitResult<String> {
    let spec = format!("{rev}^{{commit}}");
    let out = read(repo, &["rev-parse", "--verify", "--quiet", &spec]).output()?;
    if out.code != 0 {
        return Err(format!("Unknown revision: {rev}"));
    }
    Ok(out.text().trim().to_string())
}

pub(super) fn conflicted_paths(repo: &Path) -> GitResult<Vec<String>> {
    let out = read(repo, &["diff", "--name-only", "--diff-filter=U", "-z"]).run()?;
    let mut paths: Vec<String> =
        out.text().split('\0').filter(|p| !p.is_empty()).map(str::to_string).collect();
    paths.dedup();
    Ok(paths)
}

pub fn merge_with(repo: &Path, rev: &str, options: &MergeOptions) -> GitResult<MergeOutcome> {
    check_name(rev)?;
    let target = rev_hash(repo, rev)?;
    let before = rev_hash(repo, "HEAD").ok();

    let mut args = vec!["merge", "--no-edit"];
    match options.mode {
        MergeMode::Default => {}
        MergeMode::FastForwardOnly => args.push("--ff-only"),
        MergeMode::NoFastForward => args.push("--no-ff"),
        MergeMode::Squash => args.push("--squash"),
    }
    if options.no_commit {
        args.push("--no-commit");
    }
    let message = options.message.as_deref().filter(|m| !m.trim().is_empty());
    if let Some(m) = message {
        args.extend(["-m", m]);
    }
    args.push(rev);
    let out = write(repo, &args).output()?;

    if out.code != 0 {
        let conflicts = conflicted_paths(repo)?;
        return if conflicts.is_empty() {
            Err(out.message())
        } else {
            Ok(MergeOutcome::Conflicts(conflicts))
        };
    }
    if out.message().contains("Already up to date") {
        return Ok(MergeOutcome::UpToDate);
    }
    let after = rev_hash(repo, "HEAD").ok();
    let staged_only = options.no_commit || options.mode == MergeMode::Squash;
    Ok(if after == Some(target) {
        MergeOutcome::FastForwarded
    } else if staged_only && after == before {
        MergeOutcome::Staged
    } else {
        MergeOutcome::Merged
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreviewConflict {
    pub path: String,
    /// git's description, e.g. "CONFLICT (contents)" or "CONFLICT (modify/delete)".
    pub kind: String,
    pub message: String,
}

#[derive(Clone, Debug, Default)]
pub struct MergePreview {
    pub up_to_date: bool,
    pub can_fast_forward: bool,
    pub conflicts: Vec<PreviewConflict>,
    /// What the merge would change compared with HEAD (conflicted files included).
    pub files: Vec<FileChange>,
}

/// What merging `rev` into HEAD would do. Does not touch index or work tree.
/// Uncommitted changes are not taken into account.
pub fn preview_merge(repo: &Path, rev: &str) -> GitResult<MergePreview> {
    check_name(rev)?;
    let target = rev_hash(repo, rev)?;
    let head = rev_hash(repo, "HEAD")?;
    let base = merge_base(repo, &head, &target)?;
    let mut preview = MergePreview {
        up_to_date: base.as_deref() == Some(&target),
        can_fast_forward: base.as_deref() == Some(&head),
        ..Default::default()
    };
    if preview.up_to_date {
        return Ok(preview);
    }

    let out = read(repo, &["merge-tree", "--write-tree", "-z", "--name-only", &head, &target])
        .output()?;
    // 0 = clean, 1 = conflicts, anything else is a real failure.
    if out.code != 0 && out.code != 1 {
        return Err(out.message());
    }
    let text = out.text();
    let mut tokens = text.split('\0');
    let tree = tokens.next().unwrap_or_default().to_string();
    let conflicted: Vec<String> =
        tokens.by_ref().take_while(|t| !t.is_empty()).map(str::to_string).collect();

    // Messages: <number of paths> <path>... <type> <message>
    let mut notes: Vec<(Vec<String>, String, String)> = Vec::new();
    while let Some(count) = tokens.next().and_then(|t| t.parse::<usize>().ok()) {
        let paths: Vec<String> = tokens.by_ref().take(count).map(str::to_string).collect();
        let (Some(kind), Some(message)) = (tokens.next(), tokens.next()) else { break };
        if kind.starts_with("CONFLICT") {
            notes.push((paths, kind.to_string(), message.trim_end().to_string()));
        }
    }
    preview.conflicts = conflicted
        .into_iter()
        .map(|path| {
            let note = notes.iter().find(|(paths, ..)| paths.contains(&path));
            PreviewConflict {
                kind: note.map(|n| n.1.clone()).unwrap_or_else(|| "CONFLICT".into()),
                message: note.map(|n| n.2.clone()).unwrap_or_default(),
                path,
            }
        })
        .collect();
    preview.files = diff_names(repo, &head, &tree)?;
    Ok(preview)
}

fn unresolved_error(repo: &Path) -> GitResult<()> {
    let conflicts = conflicted_paths(repo)?;
    if conflicts.is_empty() {
        return Ok(());
    }
    Err(format!("Resolve these conflicts first:\n{}", conflicts.join("\n")))
}

/// Continue the stopped merge / rebase / cherry-pick / revert. A rebase may
/// stop again on the next commit; that comes back as an error with
/// [`operation_in_progress`] still set.
pub fn continue_operation(repo: &Path) -> GitResult<String> {
    let operation = operation_in_progress(repo).ok_or("There is nothing to continue.")?;
    unresolved_error(repo)?;
    Ok(write(repo, &[operation, "--continue"]).run()?.message())
}

/// Leave out the current commit of a rebase / cherry-pick / revert.
pub fn skip_operation(repo: &Path) -> GitResult<String> {
    match operation_in_progress(repo) {
        Some("merge") => Err("A merge cannot be skipped; abort it instead.".into()),
        Some(operation) => Ok(write(repo, &[operation, "--skip"]).run()?.message()),
        None => Err("There is nothing to skip.".into()),
    }
}

/// Get out of conflicts that belong to no operation (squash merge, stash
/// apply): `git reset --merge`. Unrelated unstaged changes are kept.
pub fn reset_conflicts(repo: &Path) -> GitResult<String> {
    Ok(write(repo, &["reset", "--merge"]).run()?.message())
}

/// The message git prepared for the commit that finishes a merge / squash /
/// cherry-pick, without comment lines.
pub fn pending_commit_message(repo: &Path) -> Option<String> {
    let dir = git_dir(repo)?;
    let text = ["MERGE_MSG", "SQUASH_MSG"]
        .iter()
        .find_map(|name| std::fs::read_to_string(dir.join(name)).ok())?;
    let kept: Vec<&str> = text.lines().filter(|l| !l.starts_with('#')).collect();
    Some(kept.join("\n").trim().to_string()).filter(|m| !m.is_empty())
}
