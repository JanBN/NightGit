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

/// Fetch and fast-forward a non-checked-out local branch to its upstream.
/// Never touches the index or working tree.
pub fn pull_branch(repo: &Path, branch: &str) -> GitResult<String> {
    check_name(branch)?;
    if !remote_list(repo)?.is_empty() {
        fetch(repo)?;
    }
    let local_ref = format!("refs/heads/{branch}");
    let wt = read(repo, &["for-each-ref", "--format=%(worktreepath)", &local_ref]).run()?;
    if !wt.text().trim().is_empty() {
        return Err(format!(
            "Branch {branch} is checked out in a worktree; switch to it to pull."
        ));
    }
    let local_oid = read(repo, &["rev-parse", "--verify", "--quiet", &local_ref])
        .output()?
        .text()
        .trim()
        .to_string();
    if local_oid.is_empty() {
        return Err(format!("Branch {branch} does not exist."));
    }
    let upstream_spec = format!("{branch}@{{upstream}}");
    let upstream_out = read(repo, &["rev-parse", "--verify", "--quiet", &upstream_spec]).output()?;
    if upstream_out.code != 0 {
        return Err(format!("Branch {branch} has no upstream."));
    }
    let upstream_oid = upstream_out.text().trim().to_string();
    if local_oid == upstream_oid {
        return Ok(format!("{branch} is already up to date."));
    }
    let anc = read(repo, &["merge-base", "--is-ancestor", &local_oid, &upstream_oid]).output()?;
    if anc.code != 0 {
        return Err(format!(
            "Cannot fast-forward {branch}: it has local commits not on its upstream."
        ));
    }
    let range = format!("{local_oid}..{upstream_oid}");
    let count: u32 = read(repo, &["rev-list", "--count", &range])
        .run()?
        .text()
        .trim()
        .parse()
        .unwrap_or(0);
    write(
        repo,
        &["update-ref", "-m", "pull (fast-forward)", &local_ref, &upstream_oid, &local_oid],
    )
    .run()?;
    let unit = if count == 1 { "commit" } else { "commits" };
    Ok(format!("Fast-forwarded {branch} by {count} {unit}."))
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

/// Return the full commit SHA of `HEAD`.
pub fn head_commit(repo: &Path) -> GitResult<String> {
    let out = read(repo, &["rev-parse", "HEAD"]).run()?;
    Ok(out.text().trim().to_string())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RemoteHostKind {
    GitHub,
    GitLab,
    Bitbucket,
    Codeberg,
}

impl RemoteHostKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::GitHub => "GitHub",
            Self::GitLab => "GitLab",
            Self::Bitbucket => "Bitbucket",
            Self::Codeberg => "Codeberg",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RemoteRef<'a> {
    Branch(&'a str),
    Commit(&'a str),
}

/// Parsed non-Azure Git web remote (GitHub, GitLab, Bitbucket, Codeberg, or
/// GitHub-compatible enterprise hosts).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WebRemote {
    pub kind: RemoteHostKind,
    /// Base repository URL without trailing slash, e.g. `https://github.com/owner/repo`.
    pub base_url: String,
}

impl WebRemote {
    /// Parse an HTTPS, HTTP, SSH, or SCP-style git remote URL into a web remote.
    /// Returns `None` for local filesystem paths and `file://` URLs.
    pub fn parse(raw: &str) -> Option<Self> {
        let trimmed = raw.trim().trim_end_matches('/');
        if trimmed.is_empty()
            || trimmed.starts_with("file://")
            || trimmed.starts_with('/')
            || trimmed.starts_with('\\')
            || (trimmed.len() >= 2 && trimmed.as_bytes()[1] == b':')
        {
            return None;
        }

        let (scheme, host_port, path) = if let Some((scheme, rest)) = trimmed.split_once("://") {
            let scheme_lower = scheme.to_ascii_lowercase();
            if !matches!(scheme_lower.as_str(), "https" | "http" | "ssh" | "git") {
                return None;
            }
            let web_scheme = if scheme_lower == "http" { "http" } else { "https" };
            let (authority, path) = rest.split_once('/')?;
            let host_port = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
            let clean_host_port = if matches!(scheme_lower.as_str(), "ssh" | "git") {
                host_port.split(':').next().unwrap_or(host_port)
            } else {
                host_port
            };
            (web_scheme, clean_host_port, path)
        } else if let Some((left, path)) = trimmed.split_once(':') {
            if left.contains('/') || left.contains('\\') {
                return None;
            }
            let host = left.rsplit_once('@').map_or(left, |(_, h)| h);
            ("https", host, path)
        } else {
            return None;
        };

        if host_port.is_empty() {
            return None;
        }
        let host = host_port.split(':').next().unwrap_or(host_port).to_ascii_lowercase();
        let repo_path = path.trim_matches('/');
        let repo_path = repo_path.strip_suffix(".git").unwrap_or(repo_path).trim_end_matches('/');
        if repo_path.is_empty() {
            return None;
        }

        let kind = if host == "gitlab.com" || host.starts_with("gitlab.") || host.contains(".gitlab.")
        {
            RemoteHostKind::GitLab
        } else if host == "bitbucket.org" || host.starts_with("bitbucket.") {
            RemoteHostKind::Bitbucket
        } else if host == "codeberg.org" {
            RemoteHostKind::Codeberg
        } else {
            RemoteHostKind::GitHub
        };

        Some(Self {
            kind,
            base_url: format!("{scheme}://{host_port}/{repo_path}"),
        })
    }

    pub fn label(&self) -> &'static str {
        self.kind.label()
    }

    /// Build a web URL pointing to `path` at `version`, optionally highlighting `line` (`1`-based `start..=end`).
    pub fn file_url(
        &self,
        path: &str,
        version: RemoteRef<'_>,
        line: Option<(usize, usize)>,
    ) -> String {
        let rev_raw = match version {
            RemoteRef::Branch(b) => b.strip_prefix("refs/heads/").unwrap_or(b),
            RemoteRef::Commit(c) => c,
        };
        let rev = encode_slash_path(rev_raw);
        let file = encode_slash_path(path.replace('\\', "/").trim_start_matches('/'));

        let mut url = match self.kind {
            RemoteHostKind::GitHub => format!("{}/blob/{rev}/{file}", self.base_url),
            RemoteHostKind::GitLab => format!("{}/-/blob/{rev}/{file}", self.base_url),
            RemoteHostKind::Bitbucket => format!("{}/src/{rev}/{file}", self.base_url),
            RemoteHostKind::Codeberg => match version {
                RemoteRef::Commit(_) => format!("{}/src/commit/{rev}/{file}", self.base_url),
                RemoteRef::Branch(_) => format!("{}/src/branch/{rev}/{file}", self.base_url),
            },
        };

        if let Some((start, end)) = line
            && start > 0
        {
            let end = end.max(start);
            match self.kind {
                RemoteHostKind::GitHub | RemoteHostKind::Codeberg => {
                    if end > start {
                        url.push_str(&format!("#L{start}-L{end}"));
                    } else {
                        url.push_str(&format!("#L{start}"));
                    }
                }
                RemoteHostKind::GitLab => {
                    if end > start {
                        url.push_str(&format!("#L{start}-{end}"));
                    } else {
                        url.push_str(&format!("#L{start}"));
                    }
                }
                RemoteHostKind::Bitbucket => {
                    if end > start {
                        url.push_str(&format!("#lines-{start}:{end}"));
                    } else {
                        url.push_str(&format!("#lines-{start}"));
                    }
                }
            }
        }
        url
    }
}

fn encode_slash_path(path: &str) -> String {
    path.split('/')
        .map(encode_url_segment)
        .collect::<Vec<_>>()
        .join("/")
}

fn encode_url_segment(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for &b in s.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_github_https_and_ssh() {
        let https = WebRemote::parse("https://github.com/owner/repo.git").unwrap();
        assert_eq!(https.kind, RemoteHostKind::GitHub);
        assert_eq!(https.base_url, "https://github.com/owner/repo");
        assert_eq!(
            https.file_url("src/main.rs", RemoteRef::Branch("main"), Some((14, 16))),
            "https://github.com/owner/repo/blob/main/src/main.rs#L14-L16"
        );
        assert_eq!(
            https.file_url("src/main.rs", RemoteRef::Commit("deadbeef"), Some((10, 10))),
            "https://github.com/owner/repo/blob/deadbeef/src/main.rs#L10"
        );

        let ssh = WebRemote::parse("git@github.com:owner/repo.git").unwrap();
        assert_eq!(ssh.base_url, "https://github.com/owner/repo");

        let ssh_scheme = WebRemote::parse("ssh://git@github.com:22/owner/repo.git").unwrap();
        assert_eq!(ssh_scheme.base_url, "https://github.com/owner/repo");
    }

    #[test]
    fn parses_gitlab_with_nested_groups() {
        let r = WebRemote::parse("git@gitlab.com:group/sub/repo.git").unwrap();
        assert_eq!(r.kind, RemoteHostKind::GitLab);
        assert_eq!(
            r.file_url("app/file name.rs", RemoteRef::Branch("feature/x"), Some((5, 9))),
            "https://gitlab.com/group/sub/repo/-/blob/feature/x/app/file%20name.rs#L5-9"
        );
    }

    #[test]
    fn parses_bitbucket_and_codeberg() {
        let bb = WebRemote::parse("https://user@bitbucket.org/team/app.git").unwrap();
        assert_eq!(bb.kind, RemoteHostKind::Bitbucket);
        assert_eq!(
            bb.file_url("a.txt", RemoteRef::Branch("main"), Some((3, 7))),
            "https://bitbucket.org/team/app/src/main/a.txt#lines-3:7"
        );

        let cb = WebRemote::parse("https://codeberg.org/org/proj.git").unwrap();
        assert_eq!(cb.kind, RemoteHostKind::Codeberg);
        assert_eq!(
            cb.file_url("a.txt", RemoteRef::Commit("abc1234"), None),
            "https://codeberg.org/org/proj/src/commit/abc1234/a.txt"
        );
    }

    #[test]
    fn rejects_local_paths() {
        assert!(WebRemote::parse(r"C:\repos\app").is_none());
        assert!(WebRemote::parse("/srv/repos/app.git").is_none());
        assert!(WebRemote::parse("file:///srv/repos/app.git").is_none());
    }
}
