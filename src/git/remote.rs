//! Remotes, creating repositories and a few sync variants.
// Not all of it is wired into the UI yet.
#![allow(dead_code)]

use super::cmd::{read, write};
use super::*;

#[derive(Clone, Debug)]
pub struct Remote {
    pub name: String,
    pub fetch_url: String,
    pub push_url: String,
}

pub fn remote_list(repo: &Path) -> GitResult<Vec<Remote>> {
    let out = read(repo, &["remote", "--verbose"]).run()?;
    let mut list: Vec<Remote> = Vec::new();
    // "name<TAB>url (fetch)"
    for line in out.text().lines() {
        let Some((name, rest)) = line.split_once('\t') else { continue };
        let (url, kind) = rest.rsplit_once(" (").unwrap_or((rest, "fetch)"));
        if list.last().is_none_or(|r| r.name != name) {
            list.push(Remote {
                name: name.to_string(),
                fetch_url: url.to_string(),
                push_url: url.to_string(),
            });
        }
        if kind == "push)"
            && let Some(remote) = list.last_mut()
        {
            remote.push_url = url.to_string();
        }
    }
    Ok(list)
}

pub fn add_remote(repo: &Path, name: &str, url: &str) -> GitResult<String> {
    check_name(name)?;
    check_name(url)?;
    Ok(write(repo, &["remote", "add", name, url]).run()?.message())
}

pub fn remove_remote(repo: &Path, name: &str) -> GitResult<String> {
    check_name(name)?;
    Ok(write(repo, &["remote", "remove", name]).run()?.message())
}

pub fn rename_remote(repo: &Path, old: &str, new: &str) -> GitResult<String> {
    check_name(old)?;
    check_name(new)?;
    Ok(write(repo, &["remote", "rename", old, new]).run()?.message())
}

pub fn set_remote_url(repo: &Path, name: &str, url: &str) -> GitResult<String> {
    check_name(name)?;
    check_name(url)?;
    Ok(write(repo, &["remote", "set-url", name, url]).run()?.message())
}

/// Clone into `dest`, which must not exist or be empty; its parent must exist.
pub fn clone_repo(url: &str, dest: &Path, recurse_submodules: bool) -> GitResult<String> {
    check_name(url)?;
    let dest = std::path::absolute(dest).map_err(|e| e.to_string())?;
    let parent = dest.parent().ok_or("Choose a folder inside a drive.")?;
    let target = dest.to_str().ok_or("Invalid folder name.")?;
    let mut args = vec!["clone", "--progress"];
    if recurse_submodules {
        args.push("--recurse-submodules");
    }
    args.extend(["--", url, target]);
    Ok(write(parent, &args).network().run()?.message())
}

/// `git init`, creating the folder if needed.
pub fn init_repo(path: &Path) -> GitResult<String> {
    std::fs::create_dir_all(path).map_err(|e| format!("Cannot create the folder: {e}"))?;
    Ok(write(path, &["init"]).run()?.message())
}

/// Remove the last commit but keep its changes staged. Returns its message so
/// it can be put back into the commit box.
pub fn undo_last_commit(repo: &Path) -> GitResult<String> {
    if let Some(operation) = operation_in_progress(repo) {
        return Err(format!("Finish or abort the {operation} first."));
    }
    let message = commit_message(repo, "HEAD")?;
    let parent = read(repo, &["rev-parse", "--verify", "--quiet", "HEAD~1"]).output()?;
    if parent.code == 0 {
        write(repo, &["reset", "--soft", "HEAD~1"]).run()?;
    } else {
        // The first commit: drop the branch ref, the index stays.
        write(repo, &["update-ref", "-d", "HEAD"]).run()?;
    }
    Ok(message)
}

/// `git pull --rebase`, stashing uncommitted changes around it.
pub fn pull_rebase(repo: &Path) -> GitResult<String> {
    Ok(write(repo, &["pull", "--rebase", "--autostash", "--progress"]).network().run()?.message())
}

/// Overwrite the upstream branch, but only if nobody pushed there since the
/// last fetch.
pub fn push_force_with_lease(repo: &Path) -> GitResult<String> {
    Ok(write(repo, &["push", "--force-with-lease", "--progress"]).network().run()?.message())
}

/// Push all tags to `remote`.
pub fn push_tags(repo: &Path, remote: &str) -> GitResult<String> {
    check_name(remote)?;
    Ok(write(repo, &["push", "--progress", remote, "--tags"]).network().run()?.message())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PullOutcome {
    UpToDate,
    /// Fast-forwarded by this many commits.
    Updated(u32),
    /// Local and remote both have commits: needs a merge or rebase by hand.
    Diverged { ahead: u32, behind: u32 },
    NoUpstream,
    /// A merge, rebase, ... is in progress; only fetched.
    Busy(&'static str),
}

/// Fetch, then update the current branch only if that is a pure fast-forward.
/// Never creates a commit and never overwrites uncommitted changes (that case
/// is an error).
pub fn pull_ff_only(repo: &Path) -> GitResult<PullOutcome> {
    if !remote_list(repo)?.is_empty() {
        fetch(repo)?;
    }
    if let Some(operation) = operation_in_progress(repo) {
        return Ok(PullOutcome::Busy(operation));
    }
    let now = status(repo)?;
    // `behind` stays 0 when the upstream branch is gone.
    if now.detached || now.upstream.is_none() {
        return Ok(PullOutcome::NoUpstream);
    }
    Ok(match (now.ahead, now.behind) {
        (_, 0) => PullOutcome::UpToDate,
        (0, behind) => {
            write(repo, &["merge", "--ff-only", "--no-autostash", "@{upstream}"]).run()?;
            PullOutcome::Updated(behind)
        }
        (ahead, behind) => PullOutcome::Diverged { ahead, behind },
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BulkOp {
    Fetch,
    PullFfOnly,
}

#[derive(Clone, Debug)]
pub struct BulkResult {
    pub repo: PathBuf,
    /// Fetch: None. Pull: what happened.
    pub outcome: GitResult<Option<PullOutcome>>,
}

/// Run `op` on all `repos`, a few at a time. `done` is called from worker
/// threads as each one finishes; the function returns when all have.
pub fn bulk(repos: &[PathBuf], op: BulkOp, done: impl Fn(BulkResult) + Sync) {
    const PARALLEL: usize = 6;
    let next = std::sync::atomic::AtomicUsize::new(0);
    std::thread::scope(|scope| {
        for _ in 0..PARALLEL.min(repos.len()) {
            scope.spawn(|| {
                while let Some(repo) = repos.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)) {
                    let outcome = match op {
                        BulkOp::Fetch => fetch(repo).map(|_| None),
                        BulkOp::PullFfOnly => pull_ff_only(repo).map(Some),
                    };
                    done(BulkResult { repo: repo.clone(), outcome });
                }
            });
        }
    });
}
