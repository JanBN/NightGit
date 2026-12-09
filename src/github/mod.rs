//! GitHub integration: remote URL parsing, deep-link URL builders,
//! issue/PR ID extraction, authentication, and REST API v3 client.
pub mod api;
pub mod auth;

use std::collections::BTreeSet;
#[cfg(windows)]
use std::ffi::OsStr;
#[cfg(windows)]
use std::os::windows::ffi::OsStrExt;
#[cfg(windows)]
use std::ptr;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct GitHubRepo {
    /// Base web URL without trailing slash, e.g. `https://github.com`
    /// or `https://github.company.com`.
    pub base_url: String,
    /// REST API base URL without trailing slash, e.g. `https://api.github.com`
    /// or `https://github.company.com/api/v3`.
    pub api_base_url: String,
    /// Hostname (used for credential lookup), e.g. `github.com`.
    pub host: String,
    /// Repository owner (user or organization).
    pub owner: String,
    /// Repository name (without `.git`).
    pub repo: String,
    /// Whether this is `github.com` (vs GitHub Enterprise Server).
    pub is_cloud: bool,
}

#[derive(Clone, Copy, Debug)]
pub enum FileVersion<'a> {
    Branch(&'a str),
    Commit(&'a str),
}

impl GitHubRepo {
    /// Detect a GitHub repository from a git remote URL.
    /// Supports `github.com` (HTTPS, HTTP, SSH, SCP-style) and optional custom GHES hosts.
    pub fn parse(url: &str) -> Option<Self> {
        Self::parse_with_custom_hosts(url, &[])
    }

    pub fn parse_with_custom_hosts(url: &str, custom_hosts: &[String]) -> Option<Self> {
        let raw = url.trim().trim_end_matches('/');
        if raw.is_empty() {
            return None;
        }

        // 1. SCP-style SSH: git@github.com:owner/repo.git
        if !raw.contains("://")
            && let Some((user_host, path)) = raw.split_once(':')
        {
            // Ignore Windows drive letters like C:\...
            if user_host.len() == 1 && user_host.chars().all(|c| c.is_ascii_alphabetic()) {
                return None;
            }
            let host = user_host.rsplit_once('@').map_or(user_host, |(_, h)| h);
            let host_lower = host.to_ascii_lowercase();
            if host_lower == "github.com" || matches_custom_host(&host_lower, custom_hosts) {
                return build_from_path("https", &host_lower, &host_lower, path);
            }
            return None;
        }

        // 2. URL with scheme (https://, http://, ssh://)
        let (scheme, rest) = raw.split_once("://")?;
        let scheme_lower = scheme.to_ascii_lowercase();
        if scheme_lower != "https" && scheme_lower != "http" && scheme_lower != "ssh" {
            return None;
        }
        let (authority, path_raw) = rest.split_once('/')?;
        let host_port = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
        let host = host_port.split(':').next().unwrap_or(host_port);
        let host_lower = host.to_ascii_lowercase();

        if host_lower != "github.com" && !matches_custom_host(&host_lower, custom_hosts) {
            return None;
        }

        let web_scheme = if scheme_lower == "http" { "http" } else { "https" };
        let web_authority = if scheme_lower == "ssh" {
            host_lower.as_str()
        } else {
            host_port
        };
        build_from_path(web_scheme, web_authority, &host_lower, path_raw)
    }

    pub fn display_slug(&self) -> String {
        format!("{}/{}", self.owner, self.repo)
    }

    pub fn repo_url(&self) -> String {
        format!(
            "{}/{}/{}",
            self.base_url,
            encode_seg(&self.owner),
            encode_seg(&self.repo)
        )
    }

    pub fn commit_url(&self, sha: &str) -> String {
        format!("{}/commit/{}", self.repo_url(), encode_seg(sha))
    }

    pub fn branch_url(&self, branch: &str) -> String {
        let b = strip_refs_heads(branch);
        format!("{}/tree/{}", self.repo_url(), encode_path(b))
    }

    pub fn file_url(&self, path: &str, version: FileVersion<'_>, line: Option<(usize, usize)>) -> String {
        let ver = match version {
            FileVersion::Branch(b) => encode_path(strip_refs_heads(b)),
            FileVersion::Commit(c) => encode_seg(c),
        };
        let rel = path.trim_start_matches('/');
        let mut url = format!("{}/blob/{}/{}", self.repo_url(), ver, encode_path(rel));
        if let Some((start, end)) = line
            && start > 0
        {
            if end > start {
                url.push_str(&format!("#L{start}-L{end}"));
            } else {
                url.push_str(&format!("#L{start}"));
            }
        }
        url
    }

    pub fn pull_requests_url(&self) -> String {
        format!("{}/pulls", self.repo_url())
    }

    pub fn pull_request_url(&self, number: u64) -> String {
        format!("{}/pull/{number}", self.repo_url())
    }

    pub fn create_pr_url(&self, source_branch: &str, target_branch: Option<&str>) -> String {
        let src = strip_refs_heads(source_branch);
        if let Some(tgt) = target_branch {
            let tgt = strip_refs_heads(tgt);
            if !tgt.is_empty() && tgt != src {
                return format!(
                    "{}/compare/{}...{}?expand=1",
                    self.repo_url(),
                    encode_path(tgt),
                    encode_path(src)
                );
            }
        }
        format!("{}/compare/{}?expand=1", self.repo_url(), encode_path(src))
    }

    pub fn actions_url(&self) -> String {
        format!("{}/actions", self.repo_url())
    }

    pub fn workflow_run_url(&self, run_id: u64) -> String {
        format!("{}/actions/runs/{run_id}", self.repo_url())
    }

    pub fn issues_url(&self) -> String {
        format!("{}/issues", self.repo_url())
    }

    pub fn issue_url(&self, number: u64) -> String {
        format!("{}/issues/{number}", self.repo_url())
    }

    pub fn releases_url(&self) -> String {
        format!("{}/releases", self.repo_url())
    }
}

fn build_from_path(
    web_scheme: &str,
    web_authority: &str,
    host_lower: &str,
    path_raw: &str,
) -> Option<GitHubRepo> {
    let clean_path = path_raw.split(['?', '#']).next().unwrap_or(path_raw);
    let segments: Vec<&str> = clean_path.split('/').filter(|s| !s.is_empty()).collect();
    if segments.len() < 2 {
        return None;
    }
    let owner = percent_decode(segments[0]);
    let repo = strip_git_suffix(&percent_decode(segments[1]));
    if owner.is_empty() || repo.is_empty() {
        return None;
    }
    let is_cloud = host_lower == "github.com";
    let base_url = format!("{web_scheme}://{web_authority}");
    let api_base_url = if is_cloud {
        "https://api.github.com".to_string()
    } else {
        format!("{base_url}/api/v3")
    };
    Some(GitHubRepo {
        base_url,
        api_base_url,
        host: host_lower.to_string(),
        owner,
        repo,
        is_cloud,
    })
}

fn matches_custom_host(host: &str, custom_hosts: &[String]) -> bool {
    custom_hosts
        .iter()
        .any(|h| h.trim().eq_ignore_ascii_case(host))
}

fn strip_git_suffix(s: &str) -> String {
    s.strip_suffix(".git").unwrap_or(s).to_string()
}

pub fn strip_refs_heads(s: &str) -> &str {
    s.strip_prefix("refs/heads/").unwrap_or(s)
}

/// Strip remote prefix (e.g. `origin/feature/foo` -> `feature/foo`) using known remote names.
pub fn strip_remote_prefix<'a>(branch: &'a str, remote_names: &[&str]) -> &'a str {
    for r in remote_names {
        if let Some(rest) = branch.strip_prefix(r).and_then(|s| s.strip_prefix('/')) {
            return rest;
        }
    }
    branch
}

/// Extract `#123` / `GH-123` issue or PR references from text (commit messages, branch names).
pub fn extract_issue_ids(text: &str) -> Vec<u64> {
    let mut ids = BTreeSet::new();
    let bytes = text.as_bytes();
    let len = bytes.len();
    let mut i = 0;
    while i < len {
        if bytes[i] == b'#' {
            // Avoid matching mid-word anchors like `foo#123` or hex-like prefixes if alphanumeric precedes `#`.
            let prev_ok = i == 0 || !bytes[i - 1].is_ascii_alphanumeric();
            if prev_ok {
                let start = i + 1;
                let mut end = start;
                while end < len && bytes[end].is_ascii_digit() {
                    end += 1;
                }
                if end > start && end - start <= 7 {
                    let next_ok = end == len || !bytes[end].is_ascii_alphanumeric();
                    if next_ok && let Ok(id) = text[start..end].parse::<u64>() && id > 0 {
                        ids.insert(id);
                    }
                }
                i = end;
                continue;
            }
        } else if (i + 3 < len)
            && bytes[i].eq_ignore_ascii_case(&b'g')
            && bytes[i + 1].eq_ignore_ascii_case(&b'h')
            && bytes[i + 2] == b'-'
            && (i == 0 || !bytes[i - 1].is_ascii_alphanumeric())
        {
            let start = i + 3;
            let mut end = start;
            while end < len && bytes[end].is_ascii_digit() {
                end += 1;
            }
            if end > start && end - start <= 7 {
                let next_ok = end == len || !bytes[end].is_ascii_alphanumeric();
                if next_ok && let Ok(id) = text[start..end].parse::<u64>() && id > 0 {
                    ids.insert(id);
                }
            }
            i = end;
            continue;
        }
        i += 1;
    }
    ids.into_iter().collect()
}

/// Detect the primary GitHub remote of a local repository (prefers `origin`, then `upstream`, then first match).
pub fn detect_repo(repo_path: &std::path::Path, custom_hosts: &[String]) -> Option<(String, GitHubRepo)> {
    let remotes = crate::git::remote_list(repo_path).ok()?;
    let mut matches: Vec<(String, GitHubRepo)> = remotes
        .into_iter()
        .filter_map(|r| {
            GitHubRepo::parse_with_custom_hosts(&r.fetch_url, custom_hosts)
                .or_else(|| GitHubRepo::parse_with_custom_hosts(&r.push_url, custom_hosts))
                .map(|gh| (r.name, gh))
        })
        .collect();
    if matches.is_empty() {
        return None;
    }
    if let Some(pos) = matches.iter().position(|(name, _)| name == "origin") {
        return Some(matches.remove(pos));
    }
    if let Some(pos) = matches.iter().position(|(name, _)| name == "upstream") {
        return Some(matches.remove(pos));
    }
    Some(matches.remove(0))
}

/// Open a URL in the user's default browser using ShellExecuteW.
#[cfg(windows)]
pub fn open_in_browser(url: &str) -> Result<(), String> {
    let url = url.trim();
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        return Err("Refusing to open non-HTTP(S) URL.".into());
    }
    let wide_open: Vec<u16> = OsStr::new("open").encode_wide().chain(std::iter::once(0)).collect();
    let wide_url: Vec<u16> = OsStr::new(url).encode_wide().chain(std::iter::once(0)).collect();

    #[link(name = "shell32")]
    unsafe extern "system" {
        fn ShellExecuteW(
            hwnd: *mut core::ffi::c_void,
            lp_operation: *const u16,
            lp_file: *const u16,
            lp_parameters: *const u16,
            lp_directory: *const u16,
            n_show_cmd: i32,
        ) -> isize;
    }

    let res = unsafe {
        ShellExecuteW(
            ptr::null_mut(),
            wide_open.as_ptr(),
            wide_url.as_ptr(),
            ptr::null(),
            ptr::null(),
            1, // SW_SHOWNORMAL
        )
    };
    if res <= 32 {
        Err(format!("Failed to open browser (ShellExecuteW returned {res})."))
    } else {
        Ok(())
    }
}

/// Open a URL in the user's default browser.
#[cfg(target_os = "macos")]
pub fn open_in_browser(url: &str) -> Result<(), String> {
    let url = url.trim();
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        return Err("Refusing to open non-HTTP(S) URL.".into());
    }
    match std::process::Command::new("/usr/bin/open").arg(url).status() {
        Ok(status) if status.success() => Ok(()),
        Ok(status) => Err(format!("Failed to open browser ({status}).")),
        Err(e) => Err(format!("Failed to open browser: {e}")),
    }
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(val) = u8::from_str_radix(&input[i + 1..i + 3], 16)
        {
            out.push(val);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub(crate) fn encode_seg(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn encode_path(s: &str) -> String {
    s.split('/')
        .map(encode_seg)
        .collect::<Vec<_>>()
        .join("/")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_github_https_and_ssh() {
        let https = GitHubRepo::parse("https://github.com/rust-lang/rust.git").unwrap();
        assert_eq!(https.host, "github.com");
        assert_eq!(https.owner, "rust-lang");
        assert_eq!(https.repo, "rust");
        assert!(https.is_cloud);
        assert_eq!(https.api_base_url, "https://api.github.com");
        assert_eq!(https.repo_url(), "https://github.com/rust-lang/rust");

        let scp = GitHubRepo::parse("git@github.com:octocat/Hello-World.git").unwrap();
        assert_eq!(scp.owner, "octocat");
        assert_eq!(scp.repo, "Hello-World");
        assert_eq!(scp.repo_url(), "https://github.com/octocat/Hello-World");

        let ssh = GitHubRepo::parse("ssh://git@github.com:22/octocat/Hello-World").unwrap();
        assert_eq!(ssh.owner, "octocat");
        assert_eq!(ssh.repo, "Hello-World");
    }

    #[test]
    fn parses_custom_ghes_host() {
        let hosts = vec!["git.corp.local".to_string()];
        let ghes = GitHubRepo::parse_with_custom_hosts("https://git.corp.local/team/app.git", &hosts).unwrap();
        assert!(!ghes.is_cloud);
        assert_eq!(ghes.host, "git.corp.local");
        assert_eq!(ghes.api_base_url, "https://git.corp.local/api/v3");
        assert_eq!(ghes.repo_url(), "https://git.corp.local/team/app");
    }

    #[test]
    fn deep_links_are_well_formed() {
        let gh = GitHubRepo::parse("https://github.com/owner/repo.git").unwrap();
        assert_eq!(
            gh.file_url("src/main.rs", FileVersion::Branch("main"), Some((10, 20))),
            "https://github.com/owner/repo/blob/main/src/main.rs#L10-L20"
        );
        assert_eq!(
            gh.file_url("src/main.rs", FileVersion::Commit("abc123"), Some((5, 5))),
            "https://github.com/owner/repo/blob/abc123/src/main.rs#L5"
        );
        assert_eq!(
            gh.create_pr_url("feat/gh", Some("main")),
            "https://github.com/owner/repo/compare/main...feat/gh?expand=1"
        );
    }

    #[test]
    fn extracts_issue_ids() {
        assert_eq!(extract_issue_ids("Fix #42 and GH-105 (ref #42)"), vec![42, 105]);
        assert_eq!(extract_issue_ids("color #1234567890"), Vec::<u64>::new());
        assert_eq!(extract_issue_ids("section#12"), Vec::<u64>::new());
    }
}
