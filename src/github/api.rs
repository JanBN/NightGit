//! GitHub REST API v3 client (Pull Requests, PR Comments, Actions Workflow Runs, Issues, Repos).
use super::auth::GitHubAuth;
use super::{GitHubRepo, encode_seg};
use serde_json::{Value, json};
use std::time::Duration;

#[derive(Clone, Debug)]
pub struct GhLabel {
    pub name: String,
    pub color: String,
}

#[derive(Clone, Debug)]
pub struct GhPullRequest {
    pub number: u64,
    pub title: String,
    pub body: String,
    pub state: String,
    pub merged: bool,
    pub draft: bool,
    pub author: String,
    pub head_ref: String,
    pub base_ref: String,
    pub html_url: String,
    pub created_at: String,
    pub updated_at: String,
    pub labels: Vec<GhLabel>,
    pub requested_reviewers: Vec<String>,
}

impl GhPullRequest {
    pub fn status_badge(&self) -> &'static str {
        if self.merged {
            "Merged"
        } else if self.state == "closed" {
            "Closed"
        } else if self.draft {
            "Draft"
        } else {
            "Open"
        }
    }
}

#[derive(Clone, Debug)]
pub struct GhPrComment {
    pub id: u64,
    pub author: String,
    pub body: String,
    pub created_at: String,
    pub path: Option<String>,
    pub line: Option<u64>,
}

#[derive(Clone, Debug)]
pub struct GhWorkflowRun {
    pub id: u64,
    pub name: String,
    pub display_title: String,
    pub status: String,
    pub conclusion: Option<String>,
    pub head_branch: String,
    pub head_sha: String,
    pub event: String,
    pub run_number: u64,
    pub html_url: String,
    pub created_at: String,
}

impl GhWorkflowRun {
    pub fn is_passing(&self) -> bool {
        self.status == "completed" && matches!(self.conclusion.as_deref(), Some("success" | "neutral" | "skipped"))
    }

    pub fn is_failing(&self) -> bool {
        self.status == "completed"
            && matches!(
                self.conclusion.as_deref(),
                Some("failure" | "timed_out" | "action_required" | "startup_failure")
            )
    }

    pub fn is_in_progress(&self) -> bool {
        self.status != "completed"
    }

    pub fn status_label(&self) -> &str {
        if self.status == "completed" {
            self.conclusion.as_deref().unwrap_or("completed")
        } else if !self.status.is_empty() {
            &self.status
        } else {
            "unknown"
        }
    }
}

#[derive(Clone, Debug)]
pub struct GhIssue {
    pub number: u64,
    pub title: String,
    pub state: String,
    pub is_pull_request: bool,
    pub author: String,
    pub labels: Vec<GhLabel>,
    pub assignees: Vec<String>,
    pub html_url: String,
    pub updated_at: String,
    pub comments: u64,
}

#[derive(Clone, Debug)]
pub struct GhRepoInfo {
    pub full_name: String,
    pub description: Option<String>,
    pub default_branch: String,
    pub clone_url: String,
    pub ssh_url: String,
    pub html_url: String,
    pub private: bool,
    pub stargazers_count: u64,
}

#[derive(Clone, Debug)]
pub struct GhCreatePrRequest {
    pub title: String,
    pub body: String,
    pub head: String,
    pub base: String,
    pub draft: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GhMergeMethod {
    #[default]
    Merge,
    Squash,
    Rebase,
}

impl GhMergeMethod {
    pub fn as_api(self) -> &'static str {
        match self {
            Self::Merge => "merge",
            Self::Squash => "squash",
            Self::Rebase => "rebase",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Merge => "Create merge commit",
            Self::Squash => "Squash and merge",
            Self::Rebase => "Rebase and merge",
        }
    }
}

#[derive(Clone, Debug)]
pub struct GhRepoOverview {
    pub auth_source: String,
    pub default_branch: Option<String>,
    pub open_prs: Vec<GhPullRequest>,
    pub recent_runs: Vec<GhWorkflowRun>,
    pub repo_info: Option<GhRepoInfo>,
}

fn agent() -> ureq::Agent {
    let tls = ureq::tls::TlsConfig::builder()
        .provider(ureq::tls::TlsProvider::NativeTls)
        .build();
    let config = ureq::Agent::config_builder()
        .tls_config(tls)
        .timeout_global(Some(Duration::from_secs(20)))
        .http_status_as_error(false)
        .build();
    ureq::Agent::new_with_config(config)
}

fn apply_headers<B>(req: ureq::RequestBuilder<B>, auth: &GitHubAuth) -> ureq::RequestBuilder<B> {
    let req = req
        .header("User-Agent", "NightGit")
        .header("Accept", "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28");
    if let Some(h) = auth.header_value() {
        req.header("Authorization", &h)
    } else {
        req
    }
}

fn get_json(url: &str, auth: &GitHubAuth) -> Result<Value, String> {
    let mut resp = apply_headers(agent().get(url), auth)
        .call()
        .map_err(|e| format!("Network error: {e}"))?;
    let status = resp.status().as_u16();
    let text = resp
        .body_mut()
        .read_to_string()
        .map_err(|e| format!("Failed to read response: {e}"))?;
    parse_api_response(status, &text)
}

fn post_json(url: &str, auth: &GitHubAuth, body: &Value) -> Result<Value, String> {
    if !auth.is_authenticated() {
        return Err("GitHub authentication required. Configure a token in Settings or sign in with `gh auth login`.".into());
    }
    let body_str = serde_json::to_string(body).map_err(|e| e.to_string())?;
    let mut resp = apply_headers(agent().post(url), auth)
        .header("Content-Type", "application/json")
        .send(&body_str)
        .map_err(|e| format!("Network error: {e}"))?;
    let status = resp.status().as_u16();
    let text = resp
        .body_mut()
        .read_to_string()
        .map_err(|e| format!("Failed to read response: {e}"))?;
    parse_api_response(status, &text)
}

fn put_json(url: &str, auth: &GitHubAuth, body: &Value) -> Result<Value, String> {
    if !auth.is_authenticated() {
        return Err("GitHub authentication required. Configure a token in Settings or sign in with `gh auth login`.".into());
    }
    let body_str = serde_json::to_string(body).map_err(|e| e.to_string())?;
    let mut resp = apply_headers(agent().put(url), auth)
        .header("Content-Type", "application/json")
        .send(&body_str)
        .map_err(|e| format!("Network error: {e}"))?;
    let status = resp.status().as_u16();
    let text = resp
        .body_mut()
        .read_to_string()
        .map_err(|e| format!("Failed to read response: {e}"))?;
    parse_api_response(status, &text)
}

fn parse_api_response(status: u16, text: &str) -> Result<Value, String> {
    if status == 401 {
        return Err("GitHub authentication failed (401). Check your token or `gh auth login`.".into());
    }
    if status == 403 {
        if let Ok(v) = serde_json::from_str::<Value>(text)
            && let Some(msg) = v.get("message").and_then(Value::as_str)
        {
            return Err(format!("GitHub access denied (403): {msg}"));
        }
        return Err("GitHub access denied or rate-limited (403). Configure a token in Settings.".into());
    }
    if status == 404 {
        return Err("GitHub resource not found (404). For private repos, configure a token in Settings.".into());
    }
    if status >= 400 {
        if let Ok(v) = serde_json::from_str::<Value>(text) {
            if let Some(msg) = v.get("message").and_then(Value::as_str) {
                if let Some(first_err) = v
                    .get("errors")
                    .and_then(Value::as_array)
                    .and_then(|arr| arr.first())
                    .and_then(|e| e.get("message").and_then(Value::as_str))
                {
                    return Err(format!("GitHub ({status}): {msg} — {first_err}"));
                }
                return Err(format!("GitHub ({status}): {msg}"));
            }
        }
        return Err(format!("GitHub HTTP {status}"));
    }
    serde_json::from_str::<Value>(text)
        .map_err(|e| format!("Invalid JSON from GitHub: {e}"))
}

fn repo_api_base(repo: &GitHubRepo) -> String {
    format!(
        "{}/repos/{}/{}",
        repo.api_base_url,
        encode_seg(&repo.owner),
        encode_seg(&repo.repo)
    )
}

pub fn fetch_repo_overview(repo: &GitHubRepo, auth: &GitHubAuth) -> Result<GhRepoOverview, String> {
    let repo_info = get_repo_info(repo, auth).ok();
    let default_branch = repo_info.as_ref().map(|r| r.default_branch.clone());
    let open_prs = list_pull_requests(repo, auth, "open")?;
    let recent_runs = list_workflow_runs(repo, auth).unwrap_or_default();
    Ok(GhRepoOverview {
        auth_source: auth.source().label().to_string(),
        default_branch,
        open_prs,
        recent_runs,
        repo_info,
    })
}

pub fn get_repo_info(repo: &GitHubRepo, auth: &GitHubAuth) -> Result<GhRepoInfo, String> {
    let val = get_json(&repo_api_base(repo), auth)?;
    parse_repo_info(&val).ok_or_else(|| "Unexpected repository payload from GitHub.".into())
}

pub fn list_pull_requests(
    repo: &GitHubRepo,
    auth: &GitHubAuth,
    state: &str,
) -> Result<Vec<GhPullRequest>, String> {
    let url = format!(
        "{}/pulls?state={}&sort=updated&direction=desc&per_page=50",
        repo_api_base(repo),
        encode_seg(state)
    );
    let val = get_json(&url, auth)?;
    let arr = val.as_array().ok_or("Expected array of pull requests from GitHub.")?;
    Ok(arr.iter().filter_map(parse_pull_request).collect())
}

pub fn create_pull_request(
    repo: &GitHubRepo,
    auth: &GitHubAuth,
    req: &GhCreatePrRequest,
) -> Result<GhPullRequest, String> {
    let url = format!("{}/pulls", repo_api_base(repo));
    let body = json!({
        "title": req.title,
        "body": req.body,
        "head": req.head,
        "base": req.base,
        "draft": req.draft,
    });
    let val = post_json(&url, auth, &body)?;
    parse_pull_request(&val).ok_or_else(|| "Unexpected PR response from GitHub.".into())
}

pub fn merge_pull_request(
    repo: &GitHubRepo,
    auth: &GitHubAuth,
    number: u64,
    method: GhMergeMethod,
) -> Result<String, String> {
    let url = format!("{}/pulls/{number}/merge", repo_api_base(repo));
    let body = json!({
        "merge_method": method.as_api(),
    });
    let val = put_json(&url, auth, &body)?;
    Ok(str_field(&val, "message").unwrap_or_else(|| format!("Pull Request #{number} merged.")))
}

pub fn list_pr_comments(
    repo: &GitHubRepo,
    auth: &GitHubAuth,
    number: u64,
) -> Result<Vec<GhPrComment>, String> {
    let issue_url = format!("{}/issues/{number}/comments?per_page=100", repo_api_base(repo));
    let review_url = format!("{}/pulls/{number}/comments?per_page=100", repo_api_base(repo));

    let mut out = Vec::new();
    if let Ok(val) = get_json(&issue_url, auth)
        && let Some(arr) = val.as_array()
    {
        for item in arr {
            if let Some(c) = parse_pr_comment(item) {
                out.push(c);
            }
        }
    }
    if let Ok(val) = get_json(&review_url, auth)
        && let Some(arr) = val.as_array()
    {
        for item in arr {
            if let Some(c) = parse_pr_comment(item) {
                out.push(c);
            }
        }
    }
    out.sort_by(|a, b| a.created_at.cmp(&b.created_at));
    Ok(out)
}

pub fn post_pr_comment(
    repo: &GitHubRepo,
    auth: &GitHubAuth,
    number: u64,
    body: &str,
) -> Result<(), String> {
    let url = format!("{}/issues/{number}/comments", repo_api_base(repo));
    post_json(&url, auth, &json!({ "body": body }))?;
    Ok(())
}

pub fn list_workflow_runs(
    repo: &GitHubRepo,
    auth: &GitHubAuth,
) -> Result<Vec<GhWorkflowRun>, String> {
    let url = format!("{}/actions/runs?per_page=35", repo_api_base(repo));
    let val = get_json(&url, auth)?;
    let arr = val
        .get("workflow_runs")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    Ok(arr.iter().filter_map(parse_workflow_run).collect())
}

pub fn list_issues(
    repo: &GitHubRepo,
    auth: &GitHubAuth,
    state: &str,
    assigned_only: bool,
) -> Result<Vec<GhIssue>, String> {
    let mut url = format!(
        "{}/issues?state={}&sort=updated&direction=desc&per_page=60",
        repo_api_base(repo),
        encode_seg(state)
    );
    if assigned_only {
        // GitHub doesn't have assignee=@me directly on /issues without username;
        // `/user` gives us the current login if authenticated.
        let api_root = if repo.is_cloud {
            "https://api.github.com"
        } else {
            repo.api_base_url.as_str()
        };
        if let Ok(me) = get_json(&format!("{api_root}/user"), auth)
            && let Some(login) = str_field(&me, "login")
        {
            url.push_str(&format!("&assignee={}", encode_seg(&login)));
        }
    }
    let val = get_json(&url, auth)?;
    let arr = val.as_array().ok_or("Expected array of issues from GitHub.")?;
    Ok(arr
        .iter()
        .filter_map(parse_issue)
        .filter(|i| !i.is_pull_request)
        .collect())
}

pub fn get_issue(
    repo: &GitHubRepo,
    auth: &GitHubAuth,
    number: u64,
) -> Result<GhIssue, String> {
    let url = format!("{}/issues/{number}", repo_api_base(repo));
    let val = get_json(&url, auth)?;
    parse_issue(&val).ok_or_else(|| format!("Issue #{number} not found."))
}

pub fn list_repos_for_clone(
    host: &str,
    owner: &str,
    auth: &GitHubAuth,
) -> Result<Vec<GhRepoInfo>, String> {
    let host_clean = host.trim().trim_end_matches('/');
    let api_base = if host_clean.is_empty() || host_clean.eq_ignore_ascii_case("github.com") {
        "https://api.github.com".to_string()
    } else if host_clean.starts_with("http://") || host_clean.starts_with("https://") {
        format!("{host_clean}/api/v3")
    } else {
        format!("https://{host_clean}/api/v3")
    };

    let owner_clean = owner.trim();
    let val = if owner_clean.is_empty() {
        if !auth.is_authenticated() {
            return Err("Enter a GitHub username/org, or sign in with a token / `gh auth login` to list your repos.".into());
        }
        get_json(&format!("{api_base}/user/repos?sort=updated&per_page=100"), auth)?
    } else {
        let org_url = format!(
            "{api_base}/orgs/{}/repos?sort=updated&per_page=100",
            encode_seg(owner_clean)
        );
        match get_json(&org_url, auth) {
            Ok(v) => v,
            Err(_) => {
                let user_url = format!(
                    "{api_base}/users/{}/repos?sort=updated&per_page=100",
                    encode_seg(owner_clean)
                );
                get_json(&user_url, auth)?
            }
        }
    };

    let arr = val.as_array().ok_or("Expected array of repositories from GitHub.")?;
    let mut repos: Vec<GhRepoInfo> = arr.iter().filter_map(parse_repo_info).collect();
    repos.sort_by(|a, b| a.full_name.to_lowercase().cmp(&b.full_name.to_lowercase()));
    Ok(repos)
}

// ---------------------------------------------------------------------------
// JSON parsers
// ---------------------------------------------------------------------------

fn str_field(v: &Value, key: &str) -> Option<String> {
    v.get(key).and_then(Value::as_str).map(ToString::to_string)
}

fn parse_labels(v: &Value) -> Vec<GhLabel> {
    v.get("labels")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|l| {
                    Some(GhLabel {
                        name: str_field(l, "name")?,
                        color: str_field(l, "color").unwrap_or_else(|| "888888".into()),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

fn parse_pull_request(v: &Value) -> Option<GhPullRequest> {
    let number = v.get("number").and_then(Value::as_u64)?;
    let title = str_field(v, "title").unwrap_or_default();
    let body = str_field(v, "body").unwrap_or_default();
    let state = str_field(v, "state").unwrap_or_else(|| "open".into());
    let merged = v.get("merged_at").is_some_and(|m| !m.is_null())
        || v.get("merged").and_then(Value::as_bool).unwrap_or(false);
    let draft = v.get("draft").and_then(Value::as_bool).unwrap_or(false);
    let author = v
        .get("user")
        .and_then(|u| str_field(u, "login"))
        .unwrap_or_else(|| "unknown".into());
    let head_ref = v
        .get("head")
        .and_then(|h| str_field(h, "ref"))
        .unwrap_or_default();
    let base_ref = v
        .get("base")
        .and_then(|b| str_field(b, "ref"))
        .unwrap_or_default();
    let html_url = str_field(v, "html_url").unwrap_or_default();
    let created_at = str_field(v, "created_at").unwrap_or_default();
    let updated_at = str_field(v, "updated_at").unwrap_or_default();
    let labels = parse_labels(v);
    let requested_reviewers = v
        .get("requested_reviewers")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|r| str_field(r, "login"))
                .collect()
        })
        .unwrap_or_default();

    Some(GhPullRequest {
        number,
        title,
        body,
        state,
        merged,
        draft,
        author,
        head_ref,
        base_ref,
        html_url,
        created_at,
        updated_at,
        labels,
        requested_reviewers,
    })
}

fn parse_pr_comment(v: &Value) -> Option<GhPrComment> {
    let id = v.get("id").and_then(Value::as_u64)?;
    let author = v
        .get("user")
        .and_then(|u| str_field(u, "login"))
        .unwrap_or_else(|| "user".into());
    let body = str_field(v, "body").unwrap_or_default();
    if body.trim().is_empty() {
        return None;
    }
    let created_at = str_field(v, "created_at").unwrap_or_default();
    let path = str_field(v, "path");
    let line = v.get("line").and_then(Value::as_u64).or_else(|| v.get("original_line").and_then(Value::as_u64));
    Some(GhPrComment {
        id,
        author,
        body,
        created_at,
        path,
        line,
    })
}

fn parse_workflow_run(v: &Value) -> Option<GhWorkflowRun> {
    let id = v.get("id").and_then(Value::as_u64)?;
    let name = str_field(v, "name").unwrap_or_else(|| "Workflow".into());
    let display_title = str_field(v, "display_title").unwrap_or_else(|| name.clone());
    let status = str_field(v, "status").unwrap_or_default();
    let conclusion = str_field(v, "conclusion");
    let head_branch = str_field(v, "head_branch").unwrap_or_default();
    let head_sha = str_field(v, "head_sha").unwrap_or_default();
    let event = str_field(v, "event").unwrap_or_default();
    let run_number = v.get("run_number").and_then(Value::as_u64).unwrap_or(0);
    let html_url = str_field(v, "html_url").unwrap_or_default();
    let created_at = str_field(v, "created_at").unwrap_or_default();

    Some(GhWorkflowRun {
        id,
        name,
        display_title,
        status,
        conclusion,
        head_branch,
        head_sha,
        event,
        run_number,
        html_url,
        created_at,
    })
}

fn parse_issue(v: &Value) -> Option<GhIssue> {
    let number = v.get("number").and_then(Value::as_u64)?;
    let title = str_field(v, "title").unwrap_or_default();
    let state = str_field(v, "state").unwrap_or_else(|| "open".into());
    let is_pull_request = v.get("pull_request").is_some_and(|p| !p.is_null());
    let author = v
        .get("user")
        .and_then(|u| str_field(u, "login"))
        .unwrap_or_else(|| "unknown".into());
    let labels = parse_labels(v);
    let assignees = v
        .get("assignees")
        .and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(|a| str_field(a, "login")).collect())
        .unwrap_or_default();
    let html_url = str_field(v, "html_url").unwrap_or_default();
    let updated_at = str_field(v, "updated_at").unwrap_or_default();
    let comments = v.get("comments").and_then(Value::as_u64).unwrap_or(0);

    Some(GhIssue {
        number,
        title,
        state,
        is_pull_request,
        author,
        labels,
        assignees,
        html_url,
        updated_at,
        comments,
    })
}

fn parse_repo_info(v: &Value) -> Option<GhRepoInfo> {
    let full_name = str_field(v, "full_name")?;
    let description = str_field(v, "description").filter(|s| !s.trim().is_empty());
    let default_branch = str_field(v, "default_branch").unwrap_or_else(|| "main".into());
    let clone_url = str_field(v, "clone_url").unwrap_or_default();
    let ssh_url = str_field(v, "ssh_url").unwrap_or_default();
    let html_url = str_field(v, "html_url").unwrap_or_default();
    let private = v.get("private").and_then(Value::as_bool).unwrap_or(false);
    let stargazers_count = v.get("stargazers_count").and_then(Value::as_u64).unwrap_or(0);
    Some(GhRepoInfo {
        full_name,
        description,
        default_branch,
        clone_url,
        ssh_url,
        html_url,
        private,
        stargazers_count,
    })
}
