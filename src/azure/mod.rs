//! Azure DevOps integration: remote URL parsing, deep-link URL builders,
//! work item ID extraction, authentication, and REST API v7.1 client.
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
pub struct AzureRepo {
    /// Base web URL without trailing slash, e.g. `https://dev.azure.com/myorg`
    /// or `https://myorg.visualstudio.com` or `https://devops.company.com/DefaultCollection`.
    pub base_url: String,
    /// Hostname (used for credential lookup), e.g. `dev.azure.com`.
    pub host: String,
    /// Organization / collection name, e.g. `myorg`.
    pub org: String,
    /// Team project name (decoded).
    pub project: String,
    /// Git repository name (decoded).
    pub repo: String,
    /// Whether this is Azure DevOps Services (`dev.azure.com` / `*.visualstudio.com`).
    pub is_cloud: bool,
}

#[derive(Clone, Copy, Debug)]
pub enum FileVersion<'a> {
    Branch(&'a str),
    Commit(&'a str),
}

impl AzureRepo {
    /// Detect an Azure DevOps repository from a git remote URL.
    /// Supports `dev.azure.com`, `*.visualstudio.com`, `ssh.dev.azure.com`,
    /// `vs-ssh.visualstudio.com`, and optional custom on-prem hosts.
    pub fn parse(url: &str) -> Option<Self> {
        Self::parse_with_custom_hosts(url, &[])
    }

    pub fn parse_with_custom_hosts(url: &str, custom_hosts: &[String]) -> Option<Self> {
        let raw = url.trim().trim_end_matches('/');
        if raw.is_empty() {
            return None;
        }

        // 1. SCP-style SSH:
        //    git@ssh.dev.azure.com:v3/{org}/{project}/{repo}
        //    {org}@vs-ssh.visualstudio.com:v3/{org}/{project}/{repo}
        if !raw.contains("://")
            && let Some((user_host, path)) = raw.split_once(':')
        {
            let host = user_host.rsplit_once('@').map_or(user_host, |(_, h)| h);
            let host_lower = host.to_ascii_lowercase();
            if host_lower == "ssh.dev.azure.com" || host_lower == "vs-ssh.visualstudio.com" {
                return parse_ssh_v3_path(path, "dev.azure.com");
            }
            if matches_custom_host(&host_lower, custom_hosts) {
                return parse_ssh_v3_path(path, &host_lower);
            }
            return None;
        }

        // 2. URL with scheme (https://, http://, ssh://)
        let (scheme, rest) = raw.split_once("://")?;
        let scheme_lower = scheme.to_ascii_lowercase();
        let (authority, path_raw) = rest.split_once('/')?;
        let host_port = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
        let host = host_port.split(':').next().unwrap_or(host_port);
        let host_lower = host.to_ascii_lowercase();

        if scheme_lower == "ssh" {
            if host_lower == "ssh.dev.azure.com" || host_lower == "vs-ssh.visualstudio.com" {
                return parse_ssh_v3_path(path_raw, "dev.azure.com");
            }
            if matches_custom_host(&host_lower, custom_hosts) {
                return parse_ssh_v3_path(path_raw, &host_lower);
            }
            return None;
        }

        if scheme_lower != "https" && scheme_lower != "http" {
            return None;
        }

        let clean_path = path_raw.split(['?', '#']).next().unwrap_or(path_raw);
        let segments: Vec<&str> = clean_path.split('/').filter(|s| !s.is_empty()).collect();

        // https://dev.azure.com/{org}/{project}/_git/{repo}
        // or https://dev.azure.com/{org}/_git/{repo} (when project == repo)
        if host_lower == "dev.azure.com" {
            let git_idx = segments.iter().position(|&s| s == "_git")?;
            if git_idx == 2 && segments.len() >= 4 {
                let org = percent_decode(segments[0]);
                let project = percent_decode(segments[1]);
                let repo = strip_git_suffix(&percent_decode(segments[3]));
                return Some(Self {
                    base_url: format!("{scheme_lower}://dev.azure.com/{}", encode_seg(&org)),
                    host: "dev.azure.com".into(),
                    org,
                    project,
                    repo,
                    is_cloud: true,
                });
            } else if git_idx == 1 && segments.len() >= 3 {
                let org = percent_decode(segments[0]);
                let repo = strip_git_suffix(&percent_decode(segments[2]));
                return Some(Self {
                    base_url: format!("{scheme_lower}://dev.azure.com/{}", encode_seg(&org)),
                    host: "dev.azure.com".into(),
                    org,
                    project: repo.clone(),
                    repo,
                    is_cloud: true,
                });
            }
            return None;
        }

        // https://{org}.visualstudio.com/{project}/_git/{repo}
        // https://{org}.visualstudio.com/DefaultCollection/{project}/_git/{repo}
        // https://{org}.visualstudio.com/_git/{repo}
        if let Some(org_sub) = host_lower.strip_suffix(".visualstudio.com")
            && !org_sub.is_empty()
            && !org_sub.contains('.')
        {
            let git_idx = segments.iter().position(|&s| s == "_git")?;
            let repo_seg = segments.get(git_idx + 1)?;
            let repo = strip_git_suffix(&percent_decode(repo_seg));
            let project = match git_idx {
                0 => repo.clone(),
                1 => percent_decode(segments[0]),
                _ => percent_decode(segments[git_idx - 1]),
            };
            let org = org_sub.to_string();
            return Some(Self {
                base_url: format!("{scheme_lower}://{host_lower}"),
                host: host_lower,
                org,
                project,
                repo,
                is_cloud: true,
            });
        }

        // Custom / on-prem Azure DevOps Server:
        // https://{host}/{collection}/{project}/_git/{repo}
        if matches_custom_host(&host_lower, custom_hosts) {
            let git_idx = segments.iter().position(|&s| s == "_git")?;
            if git_idx >= 2 && segments.len() > git_idx + 1 {
                let collection = percent_decode(segments[..git_idx - 1].join("/").as_str());
                let project = percent_decode(segments[git_idx - 1]);
                let repo = strip_git_suffix(&percent_decode(segments[git_idx + 1]));
                let prefix = segments[..git_idx - 1].join("/");
                return Some(Self {
                    base_url: format!("{scheme_lower}://{host_port}/{prefix}"),
                    host: host_lower,
                    org: collection,
                    project,
                    repo,
                    is_cloud: false,
                });
            }
        }

        None
    }

    pub fn display_slug(&self) -> String {
        format!("{}/{}/{}", self.org, self.project, self.repo)
    }

    /// Base URL for project-scoped APIs: `{base_url}/{project}`
    pub fn project_url(&self) -> String {
        format!("{}/{}", self.base_url, encode_seg(&self.project))
    }

    pub fn repo_url(&self) -> String {
        format!("{}/_git/{}", self.project_url(), encode_seg(&self.repo))
    }

    pub fn commit_url(&self, sha: &str) -> String {
        format!("{}/commit/{}", self.repo_url(), encode_seg(sha))
    }

    pub fn branch_url(&self, branch: &str) -> String {
        let b = strip_refs_heads(branch);
        format!("{}?version=GB{}", self.repo_url(), encode_query_val(b))
    }

    pub fn file_url(&self, path: &str, version: FileVersion<'_>, line: Option<(usize, usize)>) -> String {
        let normalized = if path.starts_with('/') {
            path.to_string()
        } else {
            format!("/{path}")
        };
        let ver = match version {
            FileVersion::Branch(b) => format!("GB{}", encode_query_val(strip_refs_heads(b))),
            FileVersion::Commit(c) => format!("GC{}", encode_query_val(c)),
        };
        let mut url = format!(
            "{}?path={}&version={ver}",
            self.repo_url(),
            encode_query_val(&normalized)
        );
        if let Some((start, end)) = line
            && start > 0
        {
            let end_line = end.max(start);
            url.push_str(&format!(
                "&line={start}&lineEnd={end_line}&lineStartColumn=1&lineEndColumn=1&lineStyle=plain"
            ));
        }
        url
    }

    pub fn pull_requests_url(&self) -> String {
        format!("{}/pullrequests", self.repo_url())
    }

    pub fn pull_request_url(&self, pr_id: u64) -> String {
        format!("{}/pullrequest/{pr_id}", self.repo_url())
    }

    pub fn create_pr_url(&self, source_branch: &str, target_branch: Option<&str>) -> String {
        let src = strip_refs_heads(source_branch);
        let mut url = format!(
            "{}/pullrequestcreate?sourceRef={}",
            self.repo_url(),
            encode_query_val(src)
        );
        if let Some(tgt) = target_branch {
            let tgt = strip_refs_heads(tgt);
            if !tgt.is_empty() && tgt != src {
                url.push_str(&format!("&targetRef={}", encode_query_val(tgt)));
            }
        }
        url
    }

    pub fn pipelines_url(&self) -> String {
        format!("{}/_build", self.project_url())
    }

    pub fn build_url(&self, build_id: u64) -> String {
        format!("{}/_build/results?buildId={build_id}", self.project_url())
    }

    pub fn boards_url(&self) -> String {
        format!("{}/_workitems", self.project_url())
    }

    pub fn work_item_url(&self, id: u64) -> String {
        format!("{}/_workitems/edit/{id}", self.project_url())
    }
}

fn parse_ssh_v3_path(path: &str, host: &str) -> Option<AzureRepo> {
    let clean = path.trim_start_matches('/');
    let parts: Vec<&str> = clean.split('/').filter(|s| !s.is_empty()).collect();
    if parts.len() >= 4 && parts[0] == "v3" {
        let org = percent_decode(parts[1]);
        let project = percent_decode(parts[2]);
        let repo = strip_git_suffix(&percent_decode(parts[3]));
        let base_url = if host == "dev.azure.com" {
            format!("https://dev.azure.com/{}", encode_seg(&org))
        } else {
            format!("https://{host}/{}", encode_seg(&org))
        };
        return Some(AzureRepo {
            base_url,
            host: host.to_string(),
            org,
            project,
            repo,
            is_cloud: host == "dev.azure.com",
        });
    }
    None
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
    branch.split_once('/').map_or(branch, |(_, rest)| rest)
}

/// Extract Azure DevOps Work Item IDs from commit messages or branch names.
/// Recognizes `AB#12345` and `#12345` (when `#` is at start or preceded by non-alphanumeric).
pub fn extract_work_item_ids(text: &str) -> Vec<u64> {
    let mut ids = BTreeSet::new();
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'#' {
            let valid_prefix = if i == 0 {
                true
            } else if i >= 2 && bytes[i - 2..i].eq_ignore_ascii_case(b"AB") {
                i == 2 || !bytes[i - 3].is_ascii_alphanumeric()
            } else {
                let prev = bytes[i - 1];
                !prev.is_ascii_alphanumeric() && prev != b'&'
            };
            if valid_prefix {
                let start = i + 1;
                let mut end = start;
                while end < bytes.len() && bytes[end].is_ascii_digit() {
                    end += 1;
                }
                let len = end - start;
                if (2..=8).contains(&len)
                    && (end == bytes.len() || !bytes[end].is_ascii_alphanumeric())
                    && let Ok(id) = text[start..end].parse::<u64>()
                    && id > 0
                {
                    ids.insert(id);
                }
                i = end;
                continue;
            }
        }
        i += 1;
    }
    ids.into_iter().collect()
}

/// Pick the best Azure DevOps remote from a list of `(remote_name, url)` pairs.
/// Prefers `origin`, then any other remote matching Azure DevOps.
pub fn detect_repo<'a>(
    remotes: impl IntoIterator<Item = (&'a str, &'a str)>,
    custom_hosts: &[String],
) -> Option<(String, AzureRepo)> {
    let mut fallback = None;
    for (name, url) in remotes {
        if let Some(az) = AzureRepo::parse_with_custom_hosts(url, custom_hosts) {
            if name == "origin" {
                return Some((name.to_string(), az));
            }
            if fallback.is_none() {
                fallback = Some((name.to_string(), az));
            }
        }
    }
    fallback
}

/// Open an `http://` or `https://` URL in the default system browser.
pub fn open_in_browser(url: &str) -> Result<(), String> {
    if !url.starts_with("https://") && !url.starts_with("http://") {
        return Err("Refusing to open non-HTTP URL.".into());
    }
    shell_open(url).map_err(|e| format!("Could not open browser: {e}"))
}

#[cfg(windows)]
fn wide_z(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
}

#[cfg(windows)]
fn shell_open(target: &str) -> std::io::Result<()> {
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
    let verb = wide_z("open");
    let file = wide_z(target);
    let rc = unsafe {
        ShellExecuteW(
            ptr::null_mut(),
            verb.as_ptr(),
            file.as_ptr(),
            ptr::null(),
            ptr::null(),
            1, // SW_SHOWNORMAL
        )
    };
    if rc > 32 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

#[cfg(target_os = "macos")]
fn shell_open(target: &str) -> std::io::Result<()> {
    let status = std::process::Command::new("/usr/bin/open").arg(target).status()?;
    if status.success() {
        Ok(())
    } else {
        Err(std::io::Error::other(format!("open failed ({status})")))
    }
}

pub(crate) fn encode_seg(s: &str) -> String {
    percent_encode_with(s, |b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~'))
}

pub(crate) fn encode_query_val(s: &str) -> String {
    percent_encode_with(s, |b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~'))
}

fn percent_encode_with(s: &str, safe: fn(u8) -> bool) -> String {
    let mut out = String::with_capacity(s.len());
    for &b in s.as_bytes() {
        if safe(b) {
            out.push(b as char);
        } else {
            out.push('%');
            out.push(HEX[(b >> 4) as usize] as char);
            out.push(HEX[(b & 0xf) as usize] as char);
        }
    }
    out
}

const HEX: &[u8; 16] = b"0123456789ABCDEF";

pub(crate) fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2]))
        {
            out.push((hi << 4) | lo);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_dev_azure_https() {
        let r = AzureRepo::parse("https://dev.azure.com/myorg/My%20Project/_git/my-repo.git")
            .expect("should parse dev.azure.com");
        assert_eq!(r.org, "myorg");
        assert_eq!(r.project, "My Project");
        assert_eq!(r.repo, "my-repo");
        assert_eq!(r.host, "dev.azure.com");
        assert!(r.is_cloud);
        assert_eq!(r.repo_url(), "https://dev.azure.com/myorg/My%20Project/_git/my-repo");
        assert_eq!(
            r.commit_url("abc123"),
            "https://dev.azure.com/myorg/My%20Project/_git/my-repo/commit/abc123"
        );
        assert_eq!(
            r.branch_url("refs/heads/feature/test"),
            "https://dev.azure.com/myorg/My%20Project/_git/my-repo?version=GBfeature%2Ftest"
        );
        assert_eq!(
            r.file_url("src/main.rs", FileVersion::Commit("deadbeef"), Some((10, 12))),
            "https://dev.azure.com/myorg/My%20Project/_git/my-repo?path=%2Fsrc%2Fmain.rs&version=GCdeadbeef&line=10&lineEnd=12&lineStartColumn=1&lineEndColumn=1&lineStyle=plain"
        );
        assert_eq!(
            r.work_item_url(42),
            "https://dev.azure.com/myorg/My%20Project/_workitems/edit/42"
        );
    }

    #[test]
    fn parse_visualstudio_and_ssh() {
        let vso = AzureRepo::parse("https://contoso.visualstudio.com/DefaultCollection/Web/_git/app")
            .expect("should parse visualstudio.com");
        assert_eq!(vso.org, "contoso");
        assert_eq!(vso.project, "Web");
        assert_eq!(vso.repo, "app");

        let ssh = AzureRepo::parse("git@ssh.dev.azure.com:v3/contoso/Web/app")
            .expect("should parse ssh.dev.azure.com");
        assert_eq!(ssh.org, "contoso");
        assert_eq!(ssh.project, "Web");
        assert_eq!(ssh.repo, "app");
        assert_eq!(ssh.repo_url(), "https://dev.azure.com/contoso/Web/_git/app");

        let ssh_vso = AzureRepo::parse("contoso@vs-ssh.visualstudio.com:v3/contoso/Web/app.git")
            .expect("should parse vs-ssh");
        assert_eq!(ssh_vso.repo, "app");
    }

    #[test]
    fn parse_custom_on_prem_host() {
        let hosts = vec!["devops.company.local".to_string()];
        let r = AzureRepo::parse_with_custom_hosts(
            "https://devops.company.local/tfs/DefaultCollection/Core/_git/backend",
            &hosts,
        )
        .expect("should parse on-prem");
        assert!(!r.is_cloud);
        assert_eq!(r.org, "tfs/DefaultCollection");
        assert_eq!(r.project, "Core");
        assert_eq!(r.repo, "backend");
        assert_eq!(
            r.repo_url(),
            "https://devops.company.local/tfs/DefaultCollection/Core/_git/backend"
        );
    }

    #[test]
    fn extract_work_items() {
        assert_eq!(
            extract_work_item_ids("fix: handle #1234 and AB#56789 (not #1 or &#39;)"),
            vec![1234, 56789]
        );
        assert_eq!(extract_work_item_ids("feature/#999-login"), vec![999]);
    }

    #[test]
    fn create_pr_url_builder() {
        let r = AzureRepo::parse("https://dev.azure.com/org/proj/_git/repo").unwrap();
        assert_eq!(
            r.create_pr_url("feature/x", Some("main")),
            "https://dev.azure.com/org/proj/_git/repo/pullrequestcreate?sourceRef=feature%2Fx&targetRef=main"
        );
    }
}
