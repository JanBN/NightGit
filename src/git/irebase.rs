//! Interactive rebase driven by a plan, without any editor.
//!
//! The todo list is written into the git folder and "edited" by copying it over
//! git's own. New messages are applied by `exec` lines, so they survive a stop
//! for conflicts followed by [`continue_operation`].
// Not all of it is wired into the UI yet.
#![allow(dead_code)]

use super::cmd::{read, write};
use super::*;

#[derive(Clone, Debug)]
pub struct RebaseCommit {
    pub hash: String,
    pub subject: String,
    /// Full message, to prefill a reword box.
    pub message: String,
    pub author: String,
    pub date: String,
    /// Already on a remote: rewriting it needs a force push.
    pub pushed: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RebaseAction {
    Pick,
    /// Keep the change, use this message.
    Reword(String),
    /// Meld into the previous commit. None = both messages concatenated.
    Squash(Option<String>),
    /// Meld into the previous commit, discard this message.
    Fixup,
    Drop,
}

#[derive(Clone, Debug)]
pub struct RebaseStep {
    pub hash: String,
    pub action: RebaseAction,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RebaseOutcome {
    Completed,
    /// Resolve, then [`continue_operation`] / [`skip_operation`] / [`abort_operation`].
    Conflicts(Vec<String>),
    /// Stopped without conflicts (e.g. a commit became empty): same three choices.
    Stopped(String),
    /// Rebase done, but re-applying the stashed changes conflicted. The changes
    /// are also still in the stash.
    AutostashConflicts(Vec<String>),
}

/// `base` is the last commit that stays untouched; empty = from the first commit.
fn range(repo: &Path, base: &str) -> GitResult<String> {
    if base.is_empty() {
        return Ok("HEAD".to_string());
    }
    check_name(base)?;
    let ancestor = read(repo, &["merge-base", "--is-ancestor", base, "HEAD"]).output()?;
    if ancestor.code != 0 {
        return Err(format!("{base} is not part of the current branch."));
    }
    Ok(format!("{base}..HEAD"))
}

/// The commits an interactive rebase onto `base` would offer, oldest first (the
/// order of the plan). Fails if there are merge commits in the range.
pub fn rebase_commits(repo: &Path, base: &str) -> GitResult<Vec<RebaseCommit>> {
    let range = range(repo, base)?;
    let merges = read(repo, &["rev-list", "--merges", "--max-count=1", &range, "--"]).run()?;
    if !merges.stdout.is_empty() {
        return Err("The range contains merge commits; they would be flattened. \
                    Choose a base after the last merge."
            .into());
    }
    let unpushed = read(repo, &["rev-list", &range, "--not", "--remotes", "--"]).run()?.text();
    let unpushed: HashSet<&str> = unpushed.lines().collect();
    let out = read(repo, &["log", "-z", "--reverse", "--topo-order", "--no-show-signature"])
        .args(&["--encoding=UTF-8", DATE_FORMAT, "--format=%H%x00%aN%x00%cd%x00%s%x00%B"])
        .args(&[&range, "--"])
        .run()?;
    let text = out.text();
    let fields: Vec<&str> = text.split('\0').collect();
    Ok(fields
        .chunks_exact(5)
        .map(|f| RebaseCommit {
            hash: f[0].to_string(),
            author: f[1].to_string(),
            date: f[2].trim_start_matches('0').to_string(),
            subject: f[3].to_string(),
            message: f[4].trim_end().to_string(),
            pushed: !unpushed.contains(f[0]),
        })
        .collect())
}

/// Identifies "this commit, possibly rewritten": author time, email and message.
const SIGNATURE: &str = "--format=%at/%ae/%B";

fn signature(repo: &Path, hash: &str) -> GitResult<String> {
    let text = read(repo, &["log", "-1", "--no-show-signature", SIGNATURE, hash, "--"]).run()?;
    let out = read(repo, &["hash-object", "--stdin"]).input(text.stdout).run()?;
    Ok(out.text().trim().to_string())
}

/// Build git's todo list; `messages[i]` belongs to file `msg-i`.
fn todo(repo: &Path, steps: &[RebaseStep]) -> GitResult<(String, Vec<String>)> {
    use RebaseAction::*;
    let kept: Vec<&RebaseStep> = steps.iter().filter(|s| s.action != Drop).collect();
    if kept.first().is_some_and(|s| matches!(s.action, Squash(_) | Fixup)) {
        return Err("The first commit cannot be squashed into a previous one.".into());
    }
    let mut todo = String::new();
    let mut messages = Vec::new();
    let mut at = 0;
    while at < kept.len() {
        // A commit and everything melded into it.
        let melded = kept[at + 1..]
            .iter()
            .take_while(|s| matches!(s.action, Squash(_) | Fixup))
            .count();
        let group = &kept[at..=at + melded];
        let message = group.iter().rev().find_map(|s| match &s.action {
            Reword(m) | Squash(Some(m)) => Some(m),
            _ => None,
        });
        if message.is_some_and(|m| m.trim().is_empty()) {
            return Err("A commit message cannot be empty.".into());
        }
        for (i, step) in group.iter().enumerate() {
            let command = match step.action {
                _ if i == 0 => "pick",
                // With a new message coming, don't let git compose one.
                Squash(_) if message.is_none() => "squash",
                _ => "fixup",
            };
            todo.push_str(&format!("{command} {}\n", step.hash));
        }
        if let Some(message) = message {
            // Only amend if HEAD really is that commit (it may have been skipped).
            let expected = signature(repo, &group[0].hash)?;
            todo.push_str(&format!(
                "exec test \"$(git log -1 --no-show-signature '{SIGNATURE}' HEAD | git hash-object --stdin)\" != {expected} \
                 || git commit --amend --allow-empty --cleanup=whitespace -F \"$(git rev-parse --git-path nightgit-rebase/msg-{})\"\n",
                messages.len()
            ));
            messages.push(format!("{}\n", message.trim_end()));
        }
        at += melded + 1;
    }
    if todo.is_empty() {
        todo.push_str("noop\n");
    }
    Ok((todo, messages))
}

/// Rewrite `base..HEAD` according to `steps` (new order, oldest first). Every
/// commit of [`rebase_commits`] must appear exactly once; use `Drop` to remove.
/// A work tree with changes to tracked files is refused unless `autostash`.
pub fn rebase_interactive(
    repo: &Path,
    base: &str,
    steps: &[RebaseStep],
    autostash: bool,
) -> GitResult<RebaseOutcome> {
    if let Some(operation) = operation_in_progress(repo) {
        return Err(format!("Finish or abort the {operation} first."));
    }
    // Protects against somebody committing since the plan was made.
    let mut actual: Vec<String> = rebase_commits(repo, base)?.into_iter().map(|c| c.hash).collect();
    let mut planned: Vec<String> = steps.iter().map(|s| s.hash.clone()).collect();
    actual.sort();
    planned.sort();
    if actual != planned {
        return Err("The branch has changed since the plan was made. Reload it.".into());
    }
    if !autostash {
        let now = status(repo)?;
        if !now.staged.is_empty() || now.unstaged.iter().any(|c| c.kind != ChangeKind::Untracked) {
            return Err("There are uncommitted changes. Commit them or enable auto-stash.".into());
        }
    }

    let (todo, messages) = todo(repo, steps)?;
    let dir = git_dir(repo).ok_or("Not a git repository.")?.join("nightgit-rebase");
    let fail = |e: std::io::Error| format!("Cannot prepare the rebase: {e}");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).map_err(fail)?;
    std::fs::write(dir.join("todo"), todo).map_err(fail)?;
    for (i, message) in messages.iter().enumerate() {
        std::fs::write(dir.join(format!("msg-{i}")), message).map_err(fail)?;
    }

    let mut args = vec![
        "-c",
        "rebase.autoSquash=false",
        "-c",
        "rebase.updateRefs=false",
        "-c",
        "rebase.missingCommitsCheck=ignore",
        "-c",
        "rebase.instructionFormat=%s",
        "rebase",
        "--interactive",
        "--no-rebase-merges",
        if autostash { "--autostash" } else { "--no-autostash" },
    ];
    args.push(if base.is_empty() { "--root" } else { base });
    // Run by git's own shell inside the work tree: no Windows path to quote.
    let out = write(repo, &args)
        .env("GIT_SEQUENCE_EDITOR", "cp \"$(git rev-parse --git-path nightgit-rebase/todo)\"")
        .output()?;

    if operation_in_progress(repo) == Some("rebase") {
        let conflicts = conflicted_paths(repo)?;
        return Ok(if conflicts.is_empty() {
            RebaseOutcome::Stopped(out.message())
        } else {
            RebaseOutcome::Conflicts(conflicts)
        });
    }
    if out.code != 0 {
        return Err(out.message());
    }
    let conflicts = conflicted_paths(repo)?;
    Ok(if conflicts.is_empty() {
        RebaseOutcome::Completed
    } else {
        RebaseOutcome::AutostashConflicts(conflicts)
    })
}
