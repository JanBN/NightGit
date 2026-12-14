//! Git backend. All functions block; call them from worker threads.
mod cmd;
mod parse;
mod branch;
mod contents;
mod conflict;
mod history;
mod irebase;
mod merging;
mod patch;
mod remote;
mod search;
mod stash;
mod submodule;
mod work;
mod worktree;
#[cfg(test)]
mod tests;

use crate::model::*;
use cmd::{read, write};
use std::collections::HashSet;
use std::path::{Component, Path, PathBuf};

pub type GitResult<T> = Result<T, String>;

// The UI picks these up step by step.
#[allow(unused_imports)]
pub use branch::*;
#[allow(unused_imports)]
pub use cmd::{
    GitCommandEntry, clear_command_log, command_log, command_log_seq, current_local_datetime_iso,
};
#[allow(unused_imports)]
pub use contents::*;
#[allow(unused_imports)]
pub use conflict::*;
#[allow(unused_imports)]
pub use history::*;
#[allow(unused_imports)]
pub use irebase::*;
#[allow(unused_imports)]
pub use merging::*;
#[allow(unused_imports)]
pub use patch::*;
#[allow(unused_imports)]
pub use remote::*;
#[allow(unused_imports)]
pub use search::*;
#[allow(unused_imports)]
pub use stash::*;
#[allow(unused_imports)]
pub use submodule::*;
#[allow(unused_imports)]
pub use work::*;
#[allow(unused_imports)]
pub use worktree::*;

/// git date format used everywhere: "08 Dec 2026 17:02" (leading zero trimmed later).
const DATE_FORMAT: &str = "--date=format-local:%d %b %Y %H:%M";

/// Whether `path` is the root of a working tree (`.git` folder, or `.git` file
/// as used by worktrees and submodules). Does not start a process.
pub fn is_repo(path: &Path) -> bool {
    let dot_git = path.join(".git");
    match std::fs::metadata(&dot_git) {
        Ok(m) if m.is_dir() => dot_git.join("HEAD").is_file(),
        Ok(m) if m.is_file() => {
            std::fs::read_to_string(&dot_git).is_ok_and(|s| s.starts_with("gitdir:"))
        }
        _ => false,
    }
}

/// Recursively find repositories below `root` (including `root`).
pub fn discover_repos(root: &Path, max_depth: usize) -> Vec<PathBuf> {
    let mut found = Vec::new();
    walk(root, max_depth, &mut found);
    found.sort();
    found
}

fn walk(dir: &Path, depth_left: usize, found: &mut Vec<PathBuf>) {
    if is_repo(dir) {
        found.push(dir.to_path_buf());
        return;
    }
    if depth_left == 0 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        // Symlinks and junctions report as neither: not followed (no cycles).
        if !entry.file_type().is_ok_and(|t| t.is_dir()) || is_skipped(&entry) {
            continue;
        }
        walk(&entry.path(), depth_left - 1, found);
    }
}

fn is_skipped(entry: &std::fs::DirEntry) -> bool {
    use std::os::windows::fs::MetadataExt;
    const HIDDEN: u32 = 0x2;
    let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
    name.starts_with('.')
        || name.starts_with('$')
        || matches!(name.as_str(), "node_modules" | "target" | "bin" | "obj")
        || entry.metadata().is_ok_and(|m| m.file_attributes() & HIDDEN != 0)
}

pub fn status(repo: &Path) -> GitResult<RepoStatus> {
    let out = read(repo, &["status", "--porcelain=v2", "--branch", "-z", "--untracked-files=all"])
        .run()?;
    Ok(parse::status(&out.text()))
}

pub fn log(repo: &Path, opts: &LogOptions) -> GitResult<Vec<Commit>> {
    let max = format!("--max-count={}", opts.max_count);
    let mut args = vec![
        "log",
        "-z",
        "--date-order",
        "--decorate=full",
        "--no-show-signature",
        "--encoding=UTF-8",
        DATE_FORMAT,
        parse::LOG_FORMAT,
        max.as_str(),
        "--ignore-missing",
    ];
    let author;
    if let Some(a) = opts.author.as_deref().filter(|a| !a.is_empty()) {
        author = format!("--author={a}");
        args.extend(["--fixed-strings", "--regexp-ignore-case", author.as_str()]);
    }
    if opts.current_branch {
        args.push("HEAD");
        if read(repo, &["merge-base", "--is-ancestor", "refs/stash^1", "HEAD"])
            .output()
            .is_ok_and(|o| o.code == 0)
        {
            args.push("refs/stash");
        }
    } else {
        match &opts.branch {
            Some(b) => {
                check_name(b)?;
                args.push(b);
            }
            None => {
                args.extend(["HEAD", "--branches", "--tags"]);
                if opts.include_remotes {
                    args.push("--remotes");
                }
                args.push("refs/stash");
            }
        }
    }
    args.push("--");

    let out = read(repo, &args).output()?;
    if out.code != 0 {
        let msg = out.message();
        // A repository without commits is not an error.
        if msg.contains("does not have any commits") {
            return Ok(Vec::new());
        }
        return Err(msg);
    }
    let mut commits = parse::log(&out.text(), opts.include_remotes);
    simplify_stash(&mut commits);
    Ok(commits)
}

/// A stash is a merge with internal "index" / "untracked" commits: show it as
/// a single commit on top of its base.
fn simplify_stash(commits: &mut Vec<Commit>) {
    let mut internal = HashSet::new();
    for c in commits.iter_mut() {
        if c.refs.iter().any(|r| r.kind == RefKind::Stash) && c.parents.len() > 1 {
            internal.extend(c.parents.drain(1..));
        }
    }
    if !internal.is_empty() {
        commits.retain(|c| !internal.contains(&c.hash));
    }
}

pub fn branches(repo: &Path) -> GitResult<Vec<Branch>> {
    let out = read(
        repo,
        &["for-each-ref", "--format=%(HEAD)%00%(refname)%00%(symref)", "refs/heads", "refs/remotes"],
    )
    .run()?;
    Ok(out
        .text()
        .lines()
        .filter_map(|line| {
            let mut f = line.split('\0');
            let (head, full, symref) = (f.next()?, f.next()?, f.next()?);
            if !symref.is_empty() {
                return None; // origin/HEAD
            }
            let (name, is_remote) = match full.strip_prefix("refs/heads/") {
                Some(n) => (n, false),
                None => (full.strip_prefix("refs/remotes/")?, true),
            };
            Some(Branch { name: name.to_string(), is_remote, is_current: head == "*" })
        })
        .collect())
}

/// Run a command that reads literal paths from stdin (no command line limit).
fn with_paths(repo: &Path, args: &[&str], paths: &[String]) -> GitResult<()> {
    // Without any path `add -A` / `reset` would act on everything.
    if paths.is_empty() {
        return Ok(());
    }
    let mut list = Vec::new();
    for p in paths {
        list.extend_from_slice(p.as_bytes());
        list.push(0);
    }
    write(repo, &["--literal-pathspecs"])
        .args(args)
        .args(&["--pathspec-from-file=-", "--pathspec-file-nul"])
        .input(list)
        .run()?;
    Ok(())
}

pub fn stage(repo: &Path, paths: &[String]) -> GitResult<()> {
    with_paths(repo, &["add", "-A"], paths)
}

pub fn stage_all(repo: &Path) -> GitResult<()> {
    write(repo, &["add", "-A"]).run()?;
    Ok(())
}

pub(crate) const EMPTY_TREE: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";

/// Tree-ish to compare/reset staged changes against when amending `HEAD`
/// (`HEAD~1`, or [`EMPTY_TREE`] for a root commit; `None` if `HEAD` is unborn).
pub(crate) fn amend_base(repo: &Path) -> GitResult<Option<String>> {
    if read(repo, &["rev-parse", "--verify", "--quiet", "HEAD"]).output()?.code != 0 {
        return Ok(None);
    }
    let has_parent = read(repo, &["rev-parse", "--verify", "--quiet", "HEAD~1"])
        .output()?
        .code
        == 0;
    Ok(Some(if has_parent { "HEAD~1".to_owned() } else { EMPTY_TREE.to_owned() }))
}

/// Staged changes relative to `HEAD`'s first parent (used while amending `HEAD`).
pub fn amend_staged_files(repo: &Path) -> GitResult<Vec<FileChange>> {
    let Some(base) = amend_base(repo)? else {
        return Ok(status(repo)?.staged);
    };
    let out = read(repo, &["diff", "--cached", "--name-status", "-z", "-M", &base, "--"]).run()?;
    Ok(parse::name_status(&out.text()))
}

fn unstage_against(repo: &Path, paths: &[String], base: Option<&str>) -> GitResult<()> {
    if paths.is_empty() {
        return Ok(());
    }
    // Unstaging only the new side of a rename would leave "old deleted" staged.
    let wanted: HashSet<&str> = paths.iter().map(String::as_str).collect();
    let mut diff_args = vec!["diff", "--cached", "--name-status", "-z", "-M"];
    if let Some(b) = base {
        diff_args.push(b);
    }
    diff_args.push("--");
    let staged = read(repo, &diff_args).run()?;
    let mut all = paths.to_vec();
    all.extend(
        parse::name_status(&staged.text())
            .into_iter()
            .filter(|c| c.kind == ChangeKind::Renamed && wanted.contains(c.path.as_str()))
            .filter_map(|c| c.old_path),
    );
    let mut reset_args = vec!["reset", "-q"];
    if let Some(b) = base {
        reset_args.push(b);
    }
    with_paths(repo, &reset_args, &all)
}

pub fn unstage(repo: &Path, paths: &[String]) -> GitResult<()> {
    // No explicit "HEAD": this form also works before the first commit.
    unstage_against(repo, paths, None)
}

/// Unstage `paths` relative to `HEAD`'s parent so they are excluded from an amended commit.
pub fn unstage_amend(repo: &Path, paths: &[String]) -> GitResult<()> {
    let base = amend_base(repo)?;
    unstage_against(repo, paths, base.as_deref())
}

pub fn unstage_all(repo: &Path) -> GitResult<()> {
    // ":/" matches nothing (an error) when there is nothing in index or HEAD.
    if status(repo)?.staged.is_empty() {
        return Ok(());
    }
    // With a pathspec, reset keeps an in-progress merge (MERGE_HEAD) alive.
    write(repo, &["reset", "-q", "--", ":/"]).run()?;
    Ok(())
}

/// Unstage every change relative to `HEAD`'s parent while amending.
pub fn unstage_all_amend(repo: &Path) -> GitResult<()> {
    let Some(base) = amend_base(repo)? else {
        return unstage_all(repo);
    };
    if amend_staged_files(repo)?.is_empty() {
        return Ok(());
    }
    write(repo, &["reset", "-q", &base, "--", ":/"]).run()?;
    Ok(())
}

/// Append repo-relative `patterns` to `.gitignore` at the repository root,
/// creating the file if missing and skipping any pattern already present.
pub fn add_to_gitignore(repo: &Path, patterns: &[String]) -> GitResult<()> {
    if patterns.is_empty() {
        return Ok(());
    }
    let path = repo.join(".gitignore");
    let mut content = match std::fs::read_to_string(&path) {
        Ok(s) => s,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(format!("Failed to read .gitignore: {e}")),
    };
    let eol = if content.contains("\r\n") { "\r\n" } else { "\n" };
    let mut existing: HashSet<String> = content.lines().map(|l| l.trim().to_owned()).collect();
    let mut to_add = Vec::new();
    for raw in patterns {
        let entry = raw.replace('\\', "/");
        if entry.is_empty() || entry == ".gitignore" || !existing.insert(entry.clone()) {
            continue;
        }
        to_add.push(entry);
    }
    if to_add.is_empty() {
        return Ok(());
    }
    if !content.is_empty() && !content.ends_with('\n') {
        content.push_str(eol);
    }
    for entry in to_add {
        content.push_str(&entry);
        content.push_str(eol);
    }
    std::fs::write(&path, content).map_err(|e| format!("Failed to write .gitignore: {e}"))
}

/// Progress state for [`purge_from_history_and_gitignore_with_progress`].
#[derive(Clone, Debug, Default)]
pub struct PurgeProgress {
    pub stage: String,
    pub current: usize,
    pub total: usize,
    pub cancelling: bool,
}

fn set_purge_stage(
    progress: &std::sync::Arc<std::sync::Mutex<PurgeProgress>>,
    stage: impl Into<String>,
    current: usize,
    total: usize,
) {
    if let Ok(mut p) = progress.lock() {
        p.stage = stage.into();
        p.current = current;
        p.total = total;
    }
}

fn parse_filter_branch_progress(line: &str) -> Option<(usize, usize)> {
    // Format: "Rewrite <hash> (<current>/<total>) (...)"
    let rest = line.strip_prefix("Rewrite ")?;
    let open = rest.find('(')?;
    let after = &rest[open + 1..];
    let close = after.find(')')?;
    let (cur, tot) = after[..close].split_once('/')?;
    Some((cur.trim().parse().ok()?, tot.trim().parse().ok()?))
}

struct TempRewriteDir(PathBuf);

impl Drop for TempRewriteDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Remove `patterns` from the index, disk, and all Git history (commits/tags),
/// then append them to `.gitignore`.
pub fn purge_from_history_and_gitignore(repo: &Path, patterns: &[String]) -> GitResult<()> {
    let progress = std::sync::Arc::new(std::sync::Mutex::new(PurgeProgress::default()));
    let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    purge_from_history_and_gitignore_with_progress(repo, patterns, &progress, &cancel)
}

/// Same as [`purge_from_history_and_gitignore`], reporting live progress and
/// supporting cancellation while `git filter-branch` runs.
pub fn purge_from_history_and_gitignore_with_progress(
    repo: &Path,
    patterns: &[String],
    progress: &std::sync::Arc<std::sync::Mutex<PurgeProgress>>,
    cancel: &std::sync::atomic::AtomicBool,
) -> GitResult<()> {
    use std::io::{BufRead, BufReader};
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};
    use std::sync::atomic::{AtomicU64, Ordering};

    static SEQ: AtomicU64 = AtomicU64::new(1);
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    let mut seen = HashSet::new();
    let mut clean_paths = Vec::new();
    for raw in patterns {
        let rel = raw.replace('\\', "/").trim_end_matches('/').to_owned();
        if rel.is_empty() || rel == ".gitignore" || !seen.insert(rel.clone()) {
            continue;
        }
        let safe = Path::new(&rel)
            .components()
            .all(|c| matches!(c, Component::Normal(_)));
        if !safe {
            return Err(format!("Refusing unsafe path: {rel}"));
        }
        clean_paths.push(rel);
    }
    if clean_paths.is_empty() {
        return Ok(());
    }

    if cancel.load(Ordering::Relaxed) {
        return Err("Cancelled by user.".into());
    }

    // 1. Remove from index and working tree on disk.
    set_purge_stage(progress, "Removing from index and disk…", 0, 0);
    write(repo, &["rm", "--cached", "--ignore-unmatch", "-r", "--"])
        .args(&clean_paths)
        .run()?;
    for rel in &clean_paths {
        let full = repo.join(rel);
        if full.symlink_metadata().is_ok() {
            let res = if full.is_dir() {
                std::fs::remove_dir_all(&full)
            } else {
                std::fs::remove_file(&full)
            };
            res.map_err(|e| format!("Failed to delete {rel}: {e}"))?;
        }
    }

    // 2. Rewrite Git history if the repository already has commits.
    if read(repo, &["rev-parse", "--verify", "HEAD"]).run().is_ok() {
        if cancel.load(Ordering::Relaxed) {
            return Err("Cancelled by user.".into());
        }

        let dirty = !read(repo, &["status", "--porcelain"]).run()?.text().trim().is_empty();
        if dirty {
            set_purge_stage(progress, "Stashing other uncommitted changes…", 0, 0);
            write(
                repo,
                &[
                    "stash",
                    "push",
                    "--include-untracked",
                    "-m",
                    "nightgit: temporary stash before history purge",
                ],
            )
            .run()?;
        }

        let quoted: Vec<String> = clean_paths
            .iter()
            .map(|p| format!("'{}'", p.replace('\'', "'\\''")))
            .collect();
        let index_filter = format!("git rm --cached --ignore-unmatch -r -- {}", quoted.join(" "));

        // Place filter-branch's temp directory outside the working tree so the file
        // watcher never sees ".git-rewrite/map/*" as 100+ untracked files.
        let temp_dir = std::env::temp_dir().join(format!(
            "nightgit-rewrite-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&temp_dir);
        let rewrite_guard = TempRewriteDir(temp_dir.clone());
        let temp_dir_arg = temp_dir.to_string_lossy().replace('\\', "/");

        set_purge_stage(progress, "Rewriting Git history…", 0, 0);
        let mut child = Command::new("git")
            .current_dir(repo)
            .args([
                "-c",
                "core.quotepath=false",
                "-c",
                "color.ui=false",
                "filter-branch",
                "-d",
                &temp_dir_arg,
                "--force",
                "--index-filter",
                &index_filter,
                "--prune-empty",
                "--tag-name-filter",
                "cat",
                "--",
                "--branches",
                "--tags",
            ])
            .env("FILTER_BRANCH_SQUELCH_WARNING", "1")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .map_err(|e| format!("Failed to start git filter-branch: {e}"))?;

        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        let err_buf = std::sync::Arc::new(std::sync::Mutex::new(String::new()));

        let prog_out = std::sync::Arc::clone(progress);
        let out_handle = std::thread::spawn(move || {
            let Some(out) = stdout else { return };
            let mut reader = BufReader::new(out);
            let mut buf = Vec::new();
            while reader.read_until(b'\n', &mut buf).unwrap_or(0) > 0 {
                let text = String::from_utf8_lossy(&buf);
                for seg in text.split('\r') {
                    let line = seg.trim();
                    if let Some((cur, tot)) = parse_filter_branch_progress(line) {
                        set_purge_stage(
                            &prog_out,
                            format!("Rewriting history ({cur}/{tot} commits)…"),
                            cur,
                            tot,
                        );
                    }
                }
                buf.clear();
            }
        });

        let err_buf_clone = std::sync::Arc::clone(&err_buf);
        let err_handle = std::thread::spawn(move || {
            let Some(err) = stderr else { return };
            let mut reader = BufReader::new(err);
            let mut line = String::new();
            while reader.read_line(&mut line).unwrap_or(0) > 0 {
                if let Ok(mut b) = err_buf_clone.lock() {
                    b.push_str(&line);
                }
                line.clear();
            }
        });

        let mut was_cancelled = false;
        let status = loop {
            if cancel.load(Ordering::Relaxed) {
                was_cancelled = true;
                let _ = child.kill();
                break child.wait();
            }
            match child.try_wait() {
                Ok(Some(s)) => break Ok(s),
                Ok(None) => std::thread::sleep(std::time::Duration::from_millis(50)),
                Err(e) => break Err(e),
            }
        };

        let _ = out_handle.join();
        let _ = err_handle.join();
        drop(rewrite_guard);

        if was_cancelled {
            if dirty {
                let _ = write(repo, &["stash", "pop"]).run();
            }
            return Err("Cancelled by user.".into());
        }

        let filter_res = match status {
            Ok(s) if s.success() => Ok(()),
            Ok(s) => {
                let msg = err_buf.lock().map(|b| b.trim().to_owned()).unwrap_or_default();
                Err(if msg.is_empty() {
                    format!("git filter-branch failed with exit code {:?}", s.code())
                } else {
                    msg
                })
            }
            Err(e) => Err(format!("git filter-branch failed: {e}")),
        };

        if dirty {
            set_purge_stage(progress, "Restoring stashed changes…", 0, 0);
            let pop_res = write(repo, &["stash", "pop"]).run();
            filter_res?;
            pop_res?;
        } else {
            filter_res?;
        }

        set_purge_stage(progress, "Cleaning up unreachable objects…", 0, 0);
        let orig_refs =
            read(repo, &["for-each-ref", "--format=%(refname)", "refs/original/"]).run()?;
        for r in orig_refs.text().lines().map(str::trim).filter(|l| !l.is_empty()) {
            write(repo, &["update-ref", "-d", r]).run()?;
        }
        write(repo, &["reflog", "expire", "--expire=now", "--all"]).run()?;
        write(repo, &["gc", "--prune=now"]).run()?;
    }

    // 3. Add patterns to .gitignore so they stay ignored.
    set_purge_stage(progress, "Updating .gitignore…", 0, 0);
    add_to_gitignore(repo, patterns)
}

/// Throw away working tree changes (deletes untracked files).
///
/// A file with unstaged changes goes back to its staged version. A change that
/// is only staged (and conflicts, renames) goes back to HEAD.
pub fn discard(repo: &Path, changes: &[FileChange]) -> GitResult<()> {
    if changes.is_empty() {
        return Ok(());
    }
    // Decide from the current state, not from a possibly stale list.
    let now = status(repo)?;

    let mut delete: Vec<String> = Vec::new(); // untracked
    let mut from_index: Vec<String> = Vec::new();
    let mut from_head: Vec<String> = Vec::new();
    for requested in changes {
        let find = |list: &[FileChange]| list.iter().find(|c| c.path == requested.path).cloned();
        let exact_staged = now.staged.contains(requested) && !now.unstaged.contains(requested);
        let (change, is_staged) = match (find(&now.unstaged), find(&now.staged)) {
            (_, Some(s)) if exact_staged => (s, true),
            (Some(u), _) => (u, false),
            (None, Some(s)) => (s, true),
            (None, None) => continue, // already clean
        };
        use ChangeKind::*;
        match change.kind {
            Untracked => delete.push(change.path),
            Modified | Deleted | TypeChanged if !is_staged => from_index.push(change.path),
            kind => {
                if kind == Renamed {
                    from_head.extend(change.old_path);
                }
                from_head.push(change.path);
            }
        }
    }

    for path in &delete {
        delete_file(repo, path)?;
    }
    let (sub_index, file_index): (Vec<String>, Vec<String>) =
        from_index.into_iter().partition(|p| now.submodules.contains(p));
    with_paths(repo, &["checkout", "-q"], &file_index)?;
    for path in &sub_index {
        discard_submodule(repo, path)?;
    }

    if !from_head.is_empty() {
        with_paths(repo, &["reset", "-q"], &from_head)?;
        // After the reset, what is in the index is exactly what HEAD has.
        let mut tracked = HashSet::new();
        for chunk in chunks(&from_head) {
            let out = read(repo, &["--literal-pathspecs", "ls-files", "-z", "--"]).args(chunk).run()?;
            tracked.extend(out.text().split('\0').map(str::to_string));
        }
        let (restore, remove): (Vec<String>, Vec<String>) =
            from_head.into_iter().partition(|p| tracked.contains(p));
        // Delete first: for a case-only rename both names are the same file.
        for path in &remove {
            delete_file(repo, path)?;
        }
        let (sub_restore, file_restore): (Vec<String>, Vec<String>) =
            restore.into_iter().partition(|p| now.submodules.contains(p));
        with_paths(repo, &["checkout", "-q"], &file_restore)?;
        for path in &sub_restore {
            discard_submodule(repo, path)?;
        }
    }
    Ok(())
}

/// Discard working tree and HEAD changes in an initialized submodule.
fn discard_submodule(repo: &Path, path: &str) -> GitResult<()> {
    let sub_dir = repo.join(path);
    if sub_dir.join(".git").exists() {
        write(&sub_dir, &["reset", "--hard", "-q"]).run()?;
        write(&sub_dir, &["clean", "-fd", "-q"]).run()?;
    }
    write(repo, &["submodule", "update", "--force", "--", path]).network().run()?;
    Ok(())
}

/// Split paths so that each group fits on a Windows command line.
fn chunks(paths: &[String]) -> Vec<&[String]> {
    const LIMIT: usize = 8000;
    let mut out = Vec::new();
    let (mut start, mut len) = (0, 0);
    for (i, p) in paths.iter().enumerate() {
        if len + p.len() + 3 > LIMIT && i > start {
            out.push(&paths[start..i]);
            (start, len) = (i, 0);
        }
        len += p.len() + 3;
    }
    if start < paths.len() {
        out.push(&paths[start..]);
    }
    out
}

/// Delete an untracked file and the folders that become empty.
fn delete_file(repo: &Path, relative: &str) -> GitResult<()> {
    let rel = Path::new(relative);
    let safe = !relative.is_empty()
        && rel
            .components()
            .all(|c| matches!(c, Component::Normal(p) if !p.eq_ignore_ascii_case(".git")));
    // git lists an untracked folder only when it is a repository of its own.
    if !safe {
        return Err(format!("Refusing to delete suspicious path: {relative}"));
    }
    let full = repo.join(rel);
    let Ok(meta) = std::fs::symlink_metadata(&full) else {
        return Ok(()); // already gone
    };
    if meta.is_dir() {
        return Err(format!("{relative} is a nested repository; delete it manually."));
    }
    if std::fs::remove_file(&full).is_err() {
        let mut perms = meta.permissions();
        perms.set_readonly(false);
        let _ = std::fs::set_permissions(&full, perms);
        std::fs::remove_file(&full).map_err(|e| format!("Cannot delete {relative}: {e}"))?;
    }
    let mut dir = full.parent();
    while let Some(d) = dir {
        // remove_dir only succeeds on an empty folder.
        if d == repo || std::fs::remove_dir(d).is_err() {
            break;
        }
        dir = d.parent();
    }
    Ok(())
}

/// Advanced options for creating or amending a commit.
#[derive(Clone, Debug, Default)]
pub struct CommitOptions {
    pub message: String,
    pub amend: bool,
    pub author_name: Option<String>,
    pub author_email: Option<String>,
    pub author_date: Option<String>,
    pub committer_name: Option<String>,
    pub committer_email: Option<String>,
    pub committer_date: Option<String>,
    pub signoff: bool,
    pub allow_empty: bool,
    pub no_verify: bool,
    /// `Some(true)` forces `-S`, `Some(false)` forces `--no-gpg-sign`, `None` uses git config.
    pub gpg_sign: Option<bool>,
}

/// Returns git's summary. With `amend`, an empty message keeps the old one.
pub fn commit(repo: &Path, message: &str, amend: bool) -> GitResult<String> {
    commit_with_options(
        repo,
        &CommitOptions { message: message.to_owned(), amend, ..Default::default() },
    )
}

/// Create or amend a commit with full control over author, dates, hooks, and signing.
pub fn commit_with_options(repo: &Path, opts: &CommitOptions) -> GitResult<String> {
    let mut args = vec!["commit"];
    if opts.amend {
        args.push("--amend");
    }
    if opts.signoff {
        args.push("--signoff");
    }
    if opts.allow_empty {
        args.push("--allow-empty");
    }
    if opts.no_verify {
        args.push("--no-verify");
    }
    match opts.gpg_sign {
        Some(true) => args.push("-S"),
        Some(false) => args.push("--no-gpg-sign"),
        None => {}
    }
    let mut git = if opts.amend && opts.message.trim().is_empty() {
        args.push("--no-edit");
        write(repo, &args)
    } else {
        args.extend(["-F", "-"]);
        write(repo, &args).input(opts.message.as_bytes().to_vec())
    };
    if let Some(v) = opts.author_name.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        git = git.env("GIT_AUTHOR_NAME", v);
    }
    if let Some(v) = opts.author_email.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        git = git.env("GIT_AUTHOR_EMAIL", v);
    }
    if let Some(v) = opts.author_date.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        git = git.env("GIT_AUTHOR_DATE", v);
    }
    if let Some(v) = opts.committer_name.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        git = git.env("GIT_COMMITTER_NAME", v);
    }
    if let Some(v) = opts.committer_email.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        git = git.env("GIT_COMMITTER_EMAIL", v);
    }
    if let Some(v) = opts.committer_date.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        git = git.env("GIT_COMMITTER_DATE", v);
    }
    Ok(git.run()?.message())
}

/// Configured `(user.name, user.email)` for the repository (empty string if unset).
pub fn commit_identity(repo: &Path) -> (String, String) {
    (
        config_value(repo, "user.name").unwrap_or_default(),
        config_value(repo, "user.email").unwrap_or_default(),
    )
}

pub fn fetch(repo: &Path) -> GitResult<String> {
    Ok(write(repo, &["fetch", "--all", "--prune", "--progress"]).network().run()?.message())
}

fn config_value(repo: &Path, key: &str) -> Option<String> {
    let out = read(repo, &["config", "--get", key]).output().ok()?;
    let value = out.text().trim().to_string();
    (out.code == 0 && !value.is_empty()).then_some(value)
}

fn current_branch(repo: &Path) -> Option<String> {
    let out = read(repo, &["symbolic-ref", "-q", "--short", "HEAD"]).output().ok()?;
    (out.code == 0).then(|| out.text().trim().to_string())
}

pub fn pull(repo: &Path) -> GitResult<String> {
    let mut args = vec!["pull", "--progress"];
    // git refuses to pull diverged branches unless told how; default to merge,
    // but respect the user's own setting.
    let configured = config_value(repo, "pull.rebase").is_some()
        || config_value(repo, "pull.ff").is_some()
        || current_branch(repo)
            .is_some_and(|b| config_value(repo, &format!("branch.{b}.rebase")).is_some());
    if !configured {
        args.push("--no-rebase");
    }
    Ok(write(repo, &args).network().run()?.message())
}

fn remotes(repo: &Path) -> GitResult<Vec<String>> {
    Ok(read(repo, &["remote"]).run()?.text().lines().map(str::to_string).collect())
}

/// Error returned by [`push`] when the repository has no configured remotes.
pub const NO_REMOTE_TO_PUSH_ERR: &str = "This repository has no remote to push to.";

/// Sets upstream on first push.
pub fn push(repo: &Path) -> GitResult<String> {
    let branch =
        current_branch(repo).ok_or("HEAD is detached: check out a branch before pushing.")?;
    let upstream_remote = config_value(repo, &format!("branch.{branch}.remote"));
    let upstream_ref = config_value(repo, &format!("branch.{branch}.merge"));

    // An upstream with a different name (feature tracking origin/main) is not a
    // push target unless the user's push.default says so.
    let same_name = upstream_ref.as_deref() == Some(&format!("refs/heads/{branch}"));
    let custom =
        matches!(config_value(repo, "push.default").as_deref(), Some("upstream" | "current"));
    if upstream_remote.is_some() && upstream_ref.is_some() && (same_name || custom) {
        return Ok(write(repo, &["push", "--progress"]).network().run()?.message());
    }

    let all = remotes(repo)?;
    let remote = config_value(repo, &format!("branch.{branch}.pushRemote"))
        .or_else(|| config_value(repo, "remote.pushDefault"))
        .or(upstream_remote.filter(|r| all.contains(r)))
        .or_else(|| all.iter().find(|r| *r == "origin").cloned())
        .or_else(|| all.first().cloned())
        .ok_or(NO_REMOTE_TO_PUSH_ERR)?;
    check_name(&remote)?;
    let refspec = format!("refs/heads/{branch}:refs/heads/{branch}");
    Ok(write(repo, &["push", "--progress", "--set-upstream"])
        .args(&[remote, refspec])
        .network()
        .run()?
        .message())
}

fn ref_exists(repo: &Path, full: &str) -> GitResult<bool> {
    Ok(read(repo, &["show-ref", "--verify", "--quiet", full]).output()?.code == 0)
}

/// Keeps a name from being read as an option.
fn check_name(name: &str) -> GitResult<()> {
    if name.is_empty() || name.starts_with('-') {
        return Err(format!("Invalid name: \"{name}\""));
    }
    Ok(())
}

fn switch(repo: &Path, args: &[&str]) -> GitResult<()> {
    write(repo, &["switch", "--no-guess"]).args(args).run()?;
    Ok(())
}

/// "origin/feature/x" -> "feature/x".
fn local_name(repo: &Path, remote_branch: &str) -> GitResult<String> {
    // Remote names may contain '/', so match against the real list.
    let local = remotes(repo)?
        .iter()
        .filter_map(|r| remote_branch.strip_prefix(r.as_str())?.strip_prefix('/'))
        .min_by_key(|rest| rest.len())
        .map(str::to_string)
        .ok_or_else(|| format!("No remote for {remote_branch}"))?;
    check_name(&local)?;
    Ok(local)
}

/// A remote branch name creates / switches to the matching local tracking branch.
pub fn checkout(repo: &Path, target: &str) -> GitResult<()> {
    check_name(target)?;
    if ref_exists(repo, &format!("refs/heads/{target}"))? {
        return switch(repo, &[target]);
    }
    let remote_ref = format!("refs/remotes/{target}");
    if ref_exists(repo, &remote_ref)? {
        let local = local_name(repo, target)?;
        return if ref_exists(repo, &format!("refs/heads/{local}"))? {
            switch(repo, &[&local])
        } else {
            switch(repo, &["--track", "-c", &local, &remote_ref])
        };
    }
    // A tag or a commit.
    switch(repo, &["--detach", target])
}

/// Creates the branch at `start` (empty = HEAD) and switches to it.
pub fn create_branch(repo: &Path, name: &str, start: &str) -> GitResult<()> {
    check_name(name)?;
    let start = if start.is_empty() { "HEAD" } else { start };
    check_name(start)?;
    // Track the start point only if it is the same branch on a remote;
    // "feature" started from origin/main must not push to main.
    let track = start.ends_with(&format!("/{name}"))
        && ref_exists(repo, &format!("refs/remotes/{start}"))?;
    let track = if track { "--track" } else { "--no-track" };
    switch(repo, &[track, "-c", name, start])
}

/// Stashes everything, untracked files included.
pub fn stash_push(repo: &Path) -> GitResult<String> {
    Ok(write(repo, &["stash", "push", "--include-untracked"]).run()?.message())
}

pub fn stash_pop(repo: &Path) -> GitResult<String> {
    // Try to bring back the staged / unstaged split as well. git changes
    // nothing when the index cannot be restored, so falling back is safe.
    let out = write(repo, &["stash", "pop", "--index"]).output()?;
    if out.code == 0 {
        return Ok(out.message());
    }
    let msg = out.message();
    if msg.contains("without --index") || msg.contains("conflicts in index") {
        return Ok(write(repo, &["stash", "pop"]).run()?.message());
    }
    Err(msg)
}

const DIFF_FLAGS: [&str; 5] =
    ["--no-color", "--no-ext-diff", "--src-prefix=a/", "--dst-prefix=b/", "--find-renames"];

/// Unified diff of one working tree file (`staged` = index vs HEAD).
pub fn diff_file(repo: &Path, change: &FileChange, staged: bool) -> GitResult<String> {
    diff_file_opts(repo, change, staged, false)
}

/// Unified diff of one working tree file with optional whitespace ignoring (`-w`).
pub fn diff_file_opts(
    repo: &Path,
    change: &FileChange,
    staged: bool,
    ignore_whitespace: bool,
) -> GitResult<String> {
    diff_file_amend_opts(repo, change, staged, false, ignore_whitespace)
}

/// Unified diff of one working tree file, comparing staged changes against `HEAD`'s parent when `amend` is true.
pub fn diff_file_amend_opts(
    repo: &Path,
    change: &FileChange,
    staged: bool,
    amend: bool,
    ignore_whitespace: bool,
) -> GitResult<String> {
    if change.kind == ChangeKind::Untracked && !staged {
        if repo.join(&change.path).is_dir() {
            return Ok(format!("{} is a nested repository.\n", change.path));
        }
        let mut git = read(repo, &["diff", "--no-index"]).args(&DIFF_FLAGS);
        if ignore_whitespace {
            git = git.args(&["-w"]);
        }
        let out = git.args(&["--", "/dev/null", change.path.as_str()]).output()?;
        // --no-index exits with 1 when the files differ.
        return match out.code {
            0 | 1 if !out.stdout.is_empty() || out.stderr.is_empty() => Ok(out.text()),
            _ => Err(out.message()),
        };
    }
    let base = if staged && amend { amend_base(repo)? } else { None };
    let mut git = read(repo, &["--literal-pathspecs", "diff"]).args(&DIFF_FLAGS);
    if staged {
        git = git.args(&["--cached"]);
    }
    if ignore_whitespace {
        git = git.args(&["-w"]);
    }
    if let Some(base) = &base {
        git = git.args(&[base]);
    }
    git = git.args(&["--"]);
    if let Some(old) = &change.old_path {
        git = git.args(&[old]);
    }
    Ok(git.args(&[&change.path]).run()?.text())
}

pub fn commit_files(repo: &Path, hash: &str) -> GitResult<Vec<FileChange>> {
    check_name(hash)?;
    let out = read(repo, &["show", "--format=", "--no-show-signature", "--name-status", "-z"])
        .args(&["--find-renames", "--diff-merges=first-parent", hash, "--"])
        .run()?;
    Ok(parse::name_status(&out.text()))
}

pub fn commit_diff(repo: &Path, hash: &str, path: &str) -> GitResult<String> {
    commit_diff_opts(repo, hash, path, false)
}

pub fn commit_diff_opts(
    repo: &Path,
    hash: &str,
    path: &str,
    ignore_whitespace: bool,
) -> GitResult<String> {
    // Limiting to the new path alone would show a rename as a plain addition.
    let old = commit_files(repo, hash)?
        .into_iter()
        .find(|c| c.path == path)
        .and_then(|c| c.old_path);
    let mut git = read(repo, &["--literal-pathspecs", "show", "--format=", "--no-show-signature"])
        .args(&["--patch", "--diff-merges=first-parent"])
        .args(&DIFF_FLAGS);
    if ignore_whitespace {
        git = git.args(&["-w"]);
    }
    git = git.args(&[hash, "--"]);
    if let Some(old) = &old {
        git = git.args(&[old]);
    }
    Ok(git.args(&[path]).run()?.text())
}

/// Full commit message body.
pub fn commit_message(repo: &Path, hash: &str) -> GitResult<String> {
    check_name(hash)?;
    let out = read(repo, &["log", "-1", "--no-show-signature", "--encoding=UTF-8", "--format=%B"])
        .args(&[hash, "--"])
        .run()?;
    Ok(out.text().trim_end().to_string())
}

fn run_named(repo: &Path, args: &[&str], names: &[&str]) -> GitResult<String> {
    for name in names {
        check_name(name)?;
    }
    Ok(write(repo, args).args(names).run()?.message())
}

/// Merge `rev` into the current branch. Conflicts are returned as an error and
/// leave the merge in progress.
pub fn merge(repo: &Path, rev: &str) -> GitResult<String> {
    run_named(repo, &["merge", "--no-edit"], &[rev])
}

/// Rebase the current branch onto `onto`.
pub fn rebase(repo: &Path, onto: &str) -> GitResult<String> {
    run_named(repo, &["rebase"], &[onto])
}

fn is_merge_commit(repo: &Path, hash: &str) -> GitResult<bool> {
    let second_parent = format!("{hash}^2");
    Ok(read(repo, &["rev-parse", "--verify", "--quiet", &second_parent]).output()?.code == 0)
}

/// Cherry-pick or revert; a merge commit is taken relative to its first parent.
fn apply_commit(repo: &Path, args: &[&str], hash: &str) -> GitResult<String> {
    check_name(hash)?;
    let mut args = args.to_vec();
    if is_merge_commit(repo, hash)? {
        args.extend(["-m", "1"]);
    }
    run_named(repo, &args, &[hash])
}

pub fn cherry_pick(repo: &Path, hash: &str) -> GitResult<String> {
    apply_commit(repo, &["cherry-pick"], hash)
}

pub fn revert(repo: &Path, hash: &str) -> GitResult<String> {
    apply_commit(repo, &["revert", "--no-edit"], hash)
}

pub fn reset(repo: &Path, hash: &str, mode: ResetMode) -> GitResult<String> {
    check_name(hash)?;
    let mode = match mode {
        ResetMode::Soft => "--soft",
        ResetMode::Mixed => "--mixed",
        ResetMode::Hard => "--hard",
    };
    Ok(write(repo, &["reset", mode, hash, "--"]).run()?.message())
}

pub fn delete_branch(repo: &Path, name: &str, force: bool) -> GitResult<String> {
    run_named(repo, &["branch", if force { "-D" } else { "-d" }], &[name])
}

/// `remote_branch` as listed by [`branches`], e.g. "origin/x".
pub fn delete_remote_branch(repo: &Path, remote_branch: &str) -> GitResult<String> {
    // The longest matching remote name wins ("a" and "a/b" may both exist).
    let all = remotes(repo)?;
    let (remote, branch) = all
        .iter()
        .filter_map(|r| Some((r, remote_branch.strip_prefix(r.as_str())?.strip_prefix('/')?)))
        .max_by_key(|(r, _)| r.len())
        .ok_or_else(|| format!("{remote_branch} is not a branch of a known remote."))?;
    check_name(remote)?;
    check_name(branch)?;
    // The full ref name makes sure a tag of the same name is left alone.
    let full = format!("refs/heads/{branch}");
    Ok(write(repo, &["push", "--progress", remote, "--delete", &full]).network().run()?.message())
}

pub fn rename_branch(repo: &Path, old: &str, new: &str) -> GitResult<String> {
    run_named(repo, &["branch", "-m"], &[old, new])
}

/// An empty `message` creates a lightweight tag; an empty `hash` tags HEAD.
pub fn create_tag(repo: &Path, name: &str, hash: &str, message: &str) -> GitResult<String> {
    check_name(name)?;
    let hash = if hash.is_empty() { "HEAD" } else { hash };
    check_name(hash)?;
    let git = if message.trim().is_empty() {
        write(repo, &["tag", "--no-sign", name, hash])
    } else {
        write(repo, &["tag", "--annotate", "--cleanup=whitespace", "-F", "-", name, hash])
            .input(message.as_bytes().to_vec())
    };
    Ok(git.run()?.message())
}

pub fn delete_tag(repo: &Path, name: &str) -> GitResult<String> {
    run_named(repo, &["tag", "-d"], &[name])
}

/// The repository's own git folder; follows the `.git` file of worktrees.
fn git_dir(repo: &Path) -> Option<PathBuf> {
    let dot_git = repo.join(".git");
    if dot_git.is_dir() {
        return Some(dot_git);
    }
    let text = std::fs::read_to_string(&dot_git).ok()?;
    // May be relative to the working tree; join() keeps absolute paths as is.
    Some(repo.join(text.strip_prefix("gitdir:")?.trim()))
}

/// "merge" | "rebase" | "cherry-pick" | "revert". Only looks at a few files.
pub fn operation_in_progress(repo: &Path) -> Option<&'static str> {
    let dir = git_dir(repo)?;
    let has = |name: &str| dir.join(name).exists();
    // Rebase first: a stopped rebase may also have CHERRY_PICK_HEAD.
    // ("rebase-apply/applying" means `git am`, which is something else.)
    if has("rebase-merge") || (has("rebase-apply") && !has("rebase-apply/applying")) {
        Some("rebase")
    } else if has("MERGE_HEAD") {
        Some("merge")
    } else if has("CHERRY_PICK_HEAD") {
        Some("cherry-pick")
    } else if has("REVERT_HEAD") {
        Some("revert")
    } else {
        // Between two commits of a longer cherry-pick / revert.
        let todo = std::fs::read_to_string(dir.join("sequencer/todo")).ok()?;
        match todo.split_whitespace().next()? {
            "pick" => Some("cherry-pick"),
            "revert" => Some("revert"),
            _ => None,
        }
    }
}

/// Abort the merge / rebase / cherry-pick / revert in progress.
pub fn abort_operation(repo: &Path) -> GitResult<String> {
    let operation = operation_in_progress(repo).ok_or("There is nothing to abort.")?;
    Ok(write(repo, &[operation, "--abort"]).run()?.message())
}

/// Signature verification status and signer metadata for a single commit.
pub fn commit_signature(repo: &Path, hash: &str) -> GitResult<CommitSignature> {
    check_name(hash)?;
    let out = read(repo, &["show", "-s", "--no-show-signature", "--format=%G?%x00%GS%x00%GK%x00%GF", hash]).run()?;
    let text = out.text();
    let mut parts = text.trim_end_matches(&['\r', '\n'][..]).split('\0');
    let code = parts.next().unwrap_or("N");
    let kind = match code {
        "G" => SignatureKind::Good,
        "B" => SignatureKind::Bad,
        "U" => SignatureKind::Unknown,
        "X" | "Y" => SignatureKind::Expired,
        "R" => SignatureKind::Revoked,
        "E" => SignatureKind::Error,
        _ => SignatureKind::None,
    };
    let signer = parts.next().unwrap_or("").trim().to_string();
    let key_id = parts.next().unwrap_or("").trim().to_string();
    let fingerprint = parts.next().unwrap_or("").trim().to_string();
    let format = if kind.is_signed() {
        if key_id.starts_with("SHA256:") || fingerprint.starts_with("SHA256:") {
            "ssh".to_string()
        } else {
            let cfg = read(repo, &["config", "--get", "gpg.format"]).output();
            cfg.ok()
                .filter(|o| o.code == 0)
                .map(|o| o.text().trim().to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "openpgp".to_string())
        }
    } else {
        String::new()
    };
    Ok(CommitSignature { kind, signer, key_id, fingerprint, format })
}

/// Read git signing configuration (`commit.gpgsign`, `gpg.format`, `user.signingkey`).
pub fn commit_signing_info(repo: &Path) -> SigningConfig {
    let get = |key: &str| -> String {
        read(repo, &["config", "--get", key])
            .output()
            .ok()
            .filter(|o| o.code == 0)
            .map(|o| o.text().trim().to_string())
            .unwrap_or_default()
    };
    let gpgsign = matches!(get("commit.gpgsign").to_ascii_lowercase().as_str(), "true" | "1" | "yes");
    let format = {
        let f = get("gpg.format");
        if f.is_empty() { "openpgp".to_string() } else { f }
    };
    let signing_key = get("user.signingkey");
    SigningConfig { gpgsign, format, signing_key }
}

/// Toggle `commit.gpgsign` in the repository's local git config.
pub fn set_commit_gpgsign(repo: &Path, enabled: bool) -> GitResult<()> {
    write(repo, &["config", "commit.gpgsign", if enabled { "true" } else { "false" }]).run()?;
    Ok(())
}

/// Read configured `commit.template` (or `.gitmessage` in the repo root), stripping `#` comment lines.
pub fn commit_template(repo: &Path) -> Option<String> {
    let path_str = read(repo, &["config", "--path", "--get", "commit.template"])
        .output()
        .ok()
        .filter(|o| o.code == 0)
        .map(|o| o.text().trim().to_string())
        .filter(|s| !s.is_empty());
    let path = match path_str {
        Some(p) => {
            let pb = PathBuf::from(&p);
            if pb.is_absolute() { pb } else { repo.join(pb) }
        }
        None => {
            let local = repo.join(".gitmessage");
            if local.is_file() { local } else { return None; }
        }
    };
    let raw = std::fs::read_to_string(path).ok()?;
    let cleaned: Vec<&str> = raw.lines().filter(|l| !l.trim_start().starts_with('#')).collect();
    let text = cleaned.join("\n").trim().to_string();
    (!text.is_empty()).then_some(text)
}

/// Recent commit messages (full subject + body) for quick recall in the commit box.
pub fn recent_commit_messages(repo: &Path, count: usize) -> Vec<String> {
    let max = format!("--max-count={count}");
    let Ok(out) = read(repo, &["log", "-z", "--no-show-signature", "--encoding=UTF-8", "--format=%B", &max])
        .output()
    else {
        return Vec::new();
    };
    if out.code != 0 {
        return Vec::new();
    }
    out.text()
        .split('\0')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}
