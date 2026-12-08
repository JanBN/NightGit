//! Azure DevOps REST API v7.1 client (Pull Requests, Builds/Pipelines, Work Items, Repos).
use super::auth::AzureAuth;
use super::{AzureRepo, encode_seg, strip_refs_heads};
use serde_json::{Value, json};
use std::time::Duration;

const API_VERSION: &str = "7.1";

#[derive(Clone, Debug)]
pub struct Reviewer {
    pub display_name: String,
    /// 10 = Approved, 5 = Approved with suggestions, 0 = No vote,
    /// -5 = Waiting for author, -10 = Rejected.
    pub vote: i32,
}

impl Reviewer {
    pub fn vote_label(&self) -> &'static str {
        match self.vote {
            10 => "Approved",
            5 => "Approved with suggestions",
            -5 => "Waiting for author",
            -10 => "Rejected",
            _ => "No vote",
        }
    }
}

#[derive(Clone, Debug)]
pub struct PullRequest {
    pub id: u64,
    pub title: String,
    pub description: String,
    pub status: String,
    pub is_draft: bool,
    pub source_branch: String,
    pub target_branch: String,
    pub created_by: String,
    pub creation_date: String,
    pub merge_status: String,
    pub reviewers: Vec<Reviewer>,
    pub url: String,
}

impl PullRequest {
    pub fn vote_summary(&self) -> (usize, usize, usize) {
        let approved = self.reviewers.iter().filter(|r| r.vote >= 5).count();
        let waiting = self.reviewers.iter().filter(|r| r.vote == -5).count();
        let rejected = self.reviewers.iter().filter(|r| r.vote <= -10).count();
        (approved, waiting, rejected)
    }

    pub fn has_conflicts(&self) -> bool {
        self.merge_status.eq_ignore_ascii_case("conflicts")
    }
}

#[derive(Clone, Debug)]
pub struct PrComment {
    pub author: String,
    pub content: String,
    pub published_date: String,
}

#[derive(Clone, Debug)]
pub struct PrThread {
    pub id: u64,
    pub status: String,
    pub file_path: Option<String>,
    pub line: Option<usize>,
    pub comments: Vec<PrComment>,
}

#[derive(Clone, Debug)]
pub struct BuildStatus {
    pub id: u64,
    pub build_number: String,
    pub definition_name: String,
    /// "completed", "inProgress", "notStarted", "cancelling", "postponed"
    pub status: String,
    /// "succeeded", "partiallySucceeded", "failed", "canceled"
    pub result: Option<String>,
    pub source_branch: String,
    pub source_version: String,
    pub url: String,
}

impl BuildStatus {
    pub fn is_success(&self) -> bool {
        self.result.as_deref() == Some("succeeded")
    }

    pub fn is_failed(&self) -> bool {
        self.result.as_deref() == Some("failed")
    }

    pub fn is_running(&self) -> bool {
        matches!(self.status.as_str(), "inProgress" | "notStarted")
    }

    pub fn summary_label(&self) -> String {
        let state = self
            .result
            .as_deref()
            .unwrap_or(self.status.as_str());
        format!("{} ({}) — #{}", self.definition_name, state, self.build_number)
    }
}

#[derive(Clone, Debug)]
pub struct WorkItem {
    pub id: u64,
    pub title: String,
    pub work_item_type: String,
    pub state: String,
    pub assigned_to: Option<String>,
    pub url: String,
}

#[derive(Clone, Debug)]
pub struct AzureProjectRepo {
    pub project: String,
    pub name: String,
    pub remote_url: String,
    pub ssh_url: String,
    pub default_branch: Option<String>,
}

#[derive(Clone, Debug)]
pub struct CreatePrRequest {
    pub source_branch: String,
    pub target_branch: String,
    pub title: String,
    pub description: String,
    pub is_draft: bool,
    pub work_item_ids: Vec<u64>,
}

#[derive(Clone, Debug)]
pub struct RepoOverview {
    pub pull_requests: Vec<PullRequest>,
    pub builds: Vec<BuildStatus>,
    pub default_branch: Option<String>,
    pub auth_source: String,
}

fn agent() -> ureq::Agent {
    let tls = ureq::tls::TlsConfig::builder()
        .provider(ureq::tls::TlsProvider::NativeTls)
        .build();
    let config = ureq::Agent::config_builder()
        .tls_config(tls)
        .timeout_global(Some(Duration::from_secs(12)))
        .http_status_as_error(false)
        .build();
    ureq::Agent::new_with_config(config)
}

fn get_json(url: &str, auth: &AzureAuth) -> Result<Value, String> {
    let header = auth
        .header_value()
        .ok_or_else(|| "No Azure DevOps credentials found. Configure a PAT in Settings or sign in with Git Credential Manager / `az login`.".to_string())?;
    let mut resp = agent()
        .get(url)
        .header("Authorization", &header)
        .header("Accept", "application/json")
        .call()
        .map_err(|e| format!("Network error: {e}"))?;
    let status = resp.status().as_u16();
    let text = resp
        .body_mut()
        .read_to_string()
        .map_err(|e| format!("Failed to read response: {e}"))?;
    parse_api_response(status, &text)
}

fn post_json(url: &str, auth: &AzureAuth, body: &Value) -> Result<Value, String> {
    let header = auth
        .header_value()
        .ok_or_else(|| "No Azure DevOps credentials found. Configure a PAT in Settings or sign in with `az login`.".to_string())?;
    let body_str = serde_json::to_string(body).map_err(|e| e.to_string())?;
    let mut resp = agent()
        .post(url)
        .header("Authorization", &header)
        .header("Accept", "application/json")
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
    if status == 401 || status == 203 {
        return Err("Azure DevOps authentication failed (401). Check your PAT or `az login`.".into());
    }
    if status == 403 {
        return Err("Azure DevOps access denied (403). Your token may lack Code / Build / Work Items scope.".into());
    }
    if status >= 400 {
        if let Ok(v) = serde_json::from_str::<Value>(text)
            && let Some(msg) = v.get("message").and_then(Value::as_str)
        {
            return Err(format!("Azure DevOps ({status}): {msg}"));
        }
        return Err(format!("Azure DevOps HTTP {status}"));
    }
    serde_json::from_str::<Value>(text)
        .map_err(|e| format!("Invalid JSON from Azure DevOps: {e}"))
}

pub fn fetch_repo_overview(repo: &AzureRepo, auth: &AzureAuth) -> Result<RepoOverview, String> {
    let default_branch = get_default_branch(repo, auth).ok().flatten();
    let pull_requests = list_pull_requests(repo, auth, "active")?;
    let builds = list_recent_builds(repo, auth, 40).unwrap_or_default();
    Ok(RepoOverview {
        pull_requests,
        builds,
        default_branch,
        auth_source: auth.source().label().to_string(),
    })
}

pub fn get_default_branch(repo: &AzureRepo, auth: &AzureAuth) -> Result<Option<String>, String> {
    let url = format!(
        "{}/_apis/git/repositories/{}?api-version={API_VERSION}",
        repo.project_url(),
        encode_seg(&repo.repo)
    );
    let v = get_json(&url, auth)?;
    Ok(v.get("defaultBranch")
        .and_then(Value::as_str)
        .map(|s| strip_refs_heads(s).to_string()))
}

pub fn list_pull_requests(
    repo: &AzureRepo,
    auth: &AzureAuth,
    status: &str,
) -> Result<Vec<PullRequest>, String> {
    let url = format!(
        "{}/_apis/git/repositories/{}/pullrequests?searchCriteria.status={}&$top=50&api-version={API_VERSION}",
        repo.project_url(),
        encode_seg(&repo.repo),
        encode_seg(status)
    );
    let v = get_json(&url, auth)?;
    let arr = v.get("value").and_then(Value::as_array).cloned().unwrap_or_default();
    Ok(arr.iter().filter_map(|item| parse_pr(repo, item)).collect())
}

pub fn create_pull_request(
    repo: &AzureRepo,
    auth: &AzureAuth,
    req: &CreatePrRequest,
) -> Result<PullRequest, String> {
    let url = format!(
        "{}/_apis/git/repositories/{}/pullrequests?api-version={API_VERSION}",
        repo.project_url(),
        encode_seg(&repo.repo)
    );
    let src = format!("refs/heads/{}", strip_refs_heads(&req.source_branch));
    let tgt = format!("refs/heads/{}", strip_refs_heads(&req.target_branch));
    let mut body = json!({
        "sourceRefName": src,
        "targetRefName": tgt,
        "title": req.title,
        "description": req.description,
        "isDraft": req.is_draft,
    });
    if !req.work_item_ids.is_empty() {
        let refs: Vec<Value> = req
            .work_item_ids
            .iter()
            .map(|id| json!({ "id": id.to_string() }))
            .collect();
        body["workItemRefs"] = Value::Array(refs);
    }
    let v = post_json(&url, auth, &body)?;
    parse_pr(repo, &v).ok_or_else(|| "Unexpected Pull Request response from Azure DevOps.".into())
}

pub fn list_pr_threads(
    repo: &AzureRepo,
    auth: &AzureAuth,
    pr_id: u64,
) -> Result<Vec<PrThread>, String> {
    let url = format!(
        "{}/_apis/git/repositories/{}/pullrequests/{pr_id}/threads?api-version={API_VERSION}",
        repo.project_url(),
        encode_seg(&repo.repo)
    );
    let v = get_json(&url, auth)?;
    let arr = v.get("value").and_then(Value::as_array).cloned().unwrap_or_default();
    let mut threads = Vec::new();
    for item in &arr {
        if item.get("isDeleted").and_then(Value::as_bool) == Some(true) {
            continue;
        }
        let id = item.get("id").and_then(Value::as_u64).unwrap_or(0);
        let status = item
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_string();
        let ctx = item.get("threadContext");
        let file_path = ctx
            .and_then(|c| c.get("filePath"))
            .and_then(Value::as_str)
            .map(ToString::to_string);
        let line = ctx
            .and_then(|c| c.get("rightFileStart").or_else(|| c.get("leftFileStart")))
            .and_then(|l| l.get("line"))
            .and_then(Value::as_u64)
            .map(|n| n as usize);
        let comments = item
            .get("comments")
            .and_then(Value::as_array)
            .map(|cs| {
                cs.iter()
                    .filter(|c| c.get("isDeleted").and_then(Value::as_bool) != Some(true))
                    .filter(|c| c.get("commentType").and_then(Value::as_str) != Some("system"))
                    .filter_map(|c| {
                        let content = c.get("content").and_then(Value::as_str)?.trim().to_string();
                        if content.is_empty() {
                            return None;
                        }
                        let author = c
                            .get("author")
                            .and_then(|a| a.get("displayName"))
                            .and_then(Value::as_str)
                            .unwrap_or("Unknown")
                            .to_string();
                        let published_date = c
                            .get("publishedDate")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string();
                        Some(PrComment { author, content, published_date })
                    })
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        if !comments.is_empty() {
            threads.push(PrThread { id, status, file_path, line, comments });
        }
    }
    Ok(threads)
}

pub fn list_recent_builds(
    repo: &AzureRepo,
    auth: &AzureAuth,
    top: usize,
) -> Result<Vec<BuildStatus>, String> {
    let url = format!(
        "{}/_apis/build/builds?$top={top}&queryOrder=queueTimeDescending&api-version={API_VERSION}",
        repo.project_url()
    );
    let v = get_json(&url, auth)?;
    let arr = v.get("value").and_then(Value::as_array).cloned().unwrap_or_default();
    let mut out = Vec::new();
    for item in &arr {
        // Filter to this repository if repository.name is present.
        if let Some(b_repo) = item
            .get("repository")
            .and_then(|r| r.get("name"))
            .and_then(Value::as_str)
            && !b_repo.eq_ignore_ascii_case(&repo.repo)
        {
            continue;
        }
        let Some(id) = item.get("id").and_then(Value::as_u64) else { continue };
        let build_number = item
            .get("buildNumber")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let definition_name = item
            .get("definition")
            .and_then(|d| d.get("name"))
            .and_then(Value::as_str)
            .unwrap_or("Pipeline")
            .to_string();
        let status = item
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_string();
        let result = item.get("result").and_then(Value::as_str).map(ToString::to_string);
        let source_branch = item
            .get("sourceBranch")
            .and_then(Value::as_str)
            .map(strip_refs_heads)
            .unwrap_or("")
            .to_string();
        let source_version = item
            .get("sourceVersion")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let url = repo.build_url(id);
        out.push(BuildStatus {
            id,
            build_number,
            definition_name,
            status,
            result,
            source_branch,
            source_version,
            url,
        });
    }
    Ok(out)
}

pub fn list_my_work_items(repo: &AzureRepo, auth: &AzureAuth) -> Result<Vec<WorkItem>, String> {
    let wiql_url = format!("{}/_apis/wit/wiql?$top=25&api-version={API_VERSION}", repo.project_url());
    let query = json!({
        "query": "SELECT [System.Id] FROM WorkItems WHERE [System.TeamProject] = @project AND [System.AssignedTo] = @Me AND [System.State] <> 'Closed' AND [System.State] <> 'Removed' AND [System.State] <> 'Done' ORDER BY [System.ChangedDate] DESC"
    });
    let res = post_json(&wiql_url, auth, &query)?;
    let ids: Vec<u64> = res
        .get("workItems")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|w| w.get("id").and_then(Value::as_u64))
                .take(25)
                .collect()
        })
        .unwrap_or_default();
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    get_work_items(repo, auth, &ids)
}

pub fn get_work_items(
    repo: &AzureRepo,
    auth: &AzureAuth,
    ids: &[u64],
) -> Result<Vec<WorkItem>, String> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let id_list: Vec<String> = ids.iter().take(50).map(u64::to_string).collect();
    let url = format!(
        "{}/_apis/wit/workitems?ids={}&fields=System.Id,System.Title,System.WorkItemType,System.State,System.AssignedTo&api-version={API_VERSION}",
        repo.project_url(),
        id_list.join(",")
    );
    let v = get_json(&url, auth)?;
    let arr = v.get("value").and_then(Value::as_array).cloned().unwrap_or_default();
    let mut items = Vec::new();
    for item in &arr {
        let Some(id) = item.get("id").and_then(Value::as_u64) else { continue };
        let fields = item.get("fields").unwrap_or(&Value::Null);
        let title = fields
            .get("System.Title")
            .and_then(Value::as_str)
            .unwrap_or("(untitled)")
            .to_string();
        let work_item_type = fields
            .get("System.WorkItemType")
            .and_then(Value::as_str)
            .unwrap_or("Work Item")
            .to_string();
        let state = fields
            .get("System.State")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let assigned_to = fields
            .get("System.AssignedTo")
            .and_then(|a| a.get("displayName"))
            .and_then(Value::as_str)
            .map(ToString::to_string);
        items.push(WorkItem {
            id,
            title,
            work_item_type,
            state,
            assigned_to,
            url: repo.work_item_url(id),
        });
    }
    Ok(items)
}

pub fn list_org_repos(
    base_url: &str,
    auth: &AzureAuth,
) -> Result<Vec<AzureProjectRepo>, String> {
    let clean_base = base_url.trim_end_matches('/');
    let url = format!("{clean_base}/_apis/git/repositories?api-version={API_VERSION}");
    let v = get_json(&url, auth)?;
    let arr = v.get("value").and_then(Value::as_array).cloned().unwrap_or_default();
    let mut repos = Vec::new();
    for item in &arr {
        let Some(name) = item.get("name").and_then(Value::as_str) else { continue };
        let project = item
            .get("project")
            .and_then(|p| p.get("name"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let remote_url = item
            .get("remoteUrl")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let ssh_url = item
            .get("sshUrl")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let default_branch = item
            .get("defaultBranch")
            .and_then(Value::as_str)
            .map(|s| strip_refs_heads(s).to_string());
        if !remote_url.is_empty() {
            repos.push(AzureProjectRepo {
                project,
                name: name.to_string(),
                remote_url,
                ssh_url,
                default_branch,
            });
        }
    }
    repos.sort_by(|a, b| a.project.cmp(&b.project).then_with(|| a.name.cmp(&b.name)));
    Ok(repos)
}

fn parse_pr(repo: &AzureRepo, item: &Value) -> Option<PullRequest> {
    let id = item.get("pullRequestId").and_then(Value::as_u64)?;
    let title = item.get("title").and_then(Value::as_str).unwrap_or("").to_string();
    let description = item
        .get("description")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let status = item
        .get("status")
        .and_then(Value::as_str)
        .unwrap_or("active")
        .to_string();
    let is_draft = item.get("isDraft").and_then(Value::as_bool).unwrap_or(false);
    let source_branch = item
        .get("sourceRefName")
        .and_then(Value::as_str)
        .map(strip_refs_heads)
        .unwrap_or("")
        .to_string();
    let target_branch = item
        .get("targetRefName")
        .and_then(Value::as_str)
        .map(strip_refs_heads)
        .unwrap_or("")
        .to_string();
    let created_by = item
        .get("createdBy")
        .and_then(|c| c.get("displayName"))
        .and_then(Value::as_str)
        .unwrap_or("Unknown")
        .to_string();
    let creation_date = item
        .get("creationDate")
        .and_then(Value::as_str)
        .unwrap_or("")
        .chars()
        .take(10)
        .collect();
    let merge_status = item
        .get("mergeStatus")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let reviewers = item
        .get("reviewers")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|r| {
                    let display_name = r.get("displayName")?.as_str()?.to_string();
                    let vote = r.get("vote").and_then(Value::as_i64).unwrap_or(0) as i32;
                    Some(Reviewer { display_name, vote })
                })
                .collect()
        })
        .unwrap_or_default();
    let url = repo.pull_request_url(id);
    Some(PullRequest {
        id,
        title,
        description,
        status,
        is_draft,
        source_branch,
        target_branch,
        created_by,
        creation_date,
        merge_status,
        reviewers,
        url,
    })
}
