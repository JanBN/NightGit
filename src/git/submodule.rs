//! Git submodules: listing, status, init, update, sync, add, deinit and removal.
use super::cmd::{read, write};
use super::*;
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SubmoduleState {
    Clean,
    Uninitialized,
    Modified,
    MergeConflict,
}

#[derive(Clone, Debug)]
pub struct Submodule {
    pub name: String,
    pub path: String,
    pub url: String,
    pub branch: Option<String>,
    pub head: String,
    pub describe: Option<String>,
    pub state: SubmoduleState,
    /// Number of dirty files inside an initialized submodule; None if uninitialized/unreadable.
    pub dirty: Option<usize>,
    /// Current branch inside an initialized submodule (or detached HEAD short hash).
    pub current_branch: Option<String>,
    /// Nesting depth (0 = top-level, 1+ = nested inside another submodule).
    pub depth: usize,
}

#[derive(Clone, Debug)]
pub struct SubmoduleCommit {
    pub hash: String,
    pub summary: String,
}

#[derive(Clone, Debug)]
pub struct SubmoduleDiff {
    pub old_sha: Option<String>,
    pub new_sha: Option<String>,
    pub dirty: bool,
    pub commits: Vec<SubmoduleCommit>,
    /// True if `new_sha` is an ancestor of `old_sha` (pointer moved backward).
    pub reversed: bool,
    pub initialized: bool,
}

#[derive(Default)]
struct GitModuleMeta {
    name: String,
    path: String,
    url: String,
    branch: Option<String>,
}

/// Read submodule metadata from `.gitmodules` (keyed by submodule path).
fn read_gitmodules(repo: &Path) -> HashMap<String, GitModuleMeta> {
    let gitmodules = repo.join(".gitmodules");
    if !gitmodules.is_file() {
        return HashMap::new();
    }
    let Ok(out) = read(repo, &["config", "--file", ".gitmodules", "--list"]).run() else {
        return HashMap::new();
    };
    let mut by_name: HashMap<String, GitModuleMeta> = HashMap::new();
    for line in out.text().lines() {
        let Some((key, val)) = line.split_once('=') else {
            continue;
        };
        let Some(rest) = key.strip_prefix("submodule.") else {
            continue;
        };
        let Some((name, field)) = rest.rsplit_once('.') else {
            continue;
        };
        let entry = by_name.entry(name.to_owned()).or_insert_with(|| GitModuleMeta {
            name: name.to_owned(),
            ..Default::default()
        });
        match field {
            "path" => entry.path = val.to_owned(),
            "url" => entry.url = val.to_owned(),
            "branch" => entry.branch = Some(val.to_owned()),
            _ => {}
        }
    }
    by_name
        .into_values()
        .filter(|m| !m.path.is_empty())
        .map(|m| (m.path.clone(), m))
        .collect()
}

/// Parse one line of `git submodule status [--recursive]`.
/// Format: `<prefix><sha1> <path>[ (<describe>)]`
fn parse_status_line(line: &str) -> Option<(SubmoduleState, String, String, Option<String>)> {
    let first = line.chars().next()?;
    let state = match first {
        ' ' => SubmoduleState::Clean,
        '-' => SubmoduleState::Uninitialized,
        '+' => SubmoduleState::Modified,
        'U' => SubmoduleState::MergeConflict,
        _ => return None,
    };
    let rest = &line[first.len_utf8()..];
    let (head, tail) = rest.split_once(' ')?;
    let (path, describe) = if let Some(idx) = tail.rfind(" (")
        && tail.ends_with(')')
    {
        (&tail[..idx], Some(tail[idx + 2..tail.len() - 1].to_owned()))
    } else {
        (tail, None)
    };
    Some((state, head.to_owned(), path.trim().to_owned(), describe))
}

/// List all submodules in `repo`, enriched with `.gitmodules` metadata and working-tree status.
pub fn submodules(repo: &Path) -> GitResult<Vec<Submodule>> {
    let meta = read_gitmodules(repo);
    let out = read(repo, &["submodule", "status", "--recursive"]).run()?;
    let mut list: Vec<Submodule> = Vec::new();
    for line in out.text().lines() {
        let Some((state, head, path, describe)) = parse_status_line(line) else {
            continue;
        };
        let m = meta.get(&path);
        let url = m
            .map(|m| m.url.clone())
            .filter(|u| !u.is_empty())
            .or_else(|| {
                let key = format!("submodule.{}.url", m.map_or(path.as_str(), |x| x.name.as_str()));
                read(repo, &["config", "--get", &key])
                    .run()
                    .ok()
                    .map(|o| o.text().trim().to_owned())
                    .filter(|u| !u.is_empty())
            })
            .unwrap_or_default();
        list.push(Submodule {
            name: m.map_or_else(|| path.clone(), |m| m.name.clone()),
            path,
            url,
            branch: m.and_then(|m| m.branch.clone()),
            head,
            describe,
            state,
            dirty: None,
            current_branch: None,
            depth: 0,
        });
    }

    // Sort by path so nested submodules appear directly under their parents, then compute depth.
    list.sort_by(|a, b| a.path.cmp(&b.path));
    let paths: Vec<String> = list.iter().map(|s| s.path.clone()).collect();
    for sub in &mut list {
        sub.depth = paths
            .iter()
            .filter(|p| {
                p.as_str() != sub.path
                    && sub.path.starts_with(p.as_str())
                    && sub.path.as_bytes().get(p.len()) == Some(&b'/')
            })
            .count();
    }

    // Inspect initialized submodules in parallel for dirty count and current branch.
    std::thread::scope(|scope| {
        for sub in &mut list {
            if sub.state == SubmoduleState::Uninitialized {
                continue;
            }
            let sub_path = repo.join(&sub.path);
            if !sub_path.is_dir() || !is_repo(&sub_path) {
                continue;
            }
            scope.spawn(move || {
                if let Ok(st) = status(&sub_path) {
                    sub.dirty = Some(st.change_count());
                    sub.current_branch = if st.detached {
                        Some(format!("detached: {}", st.branch))
                    } else if !st.branch.is_empty() {
                        Some(st.branch)
                    } else {
                        None
                    };
                }
            });
        }
    });

    Ok(list)
}

pub fn submodule_add(
    repo: &Path,
    url: &str,
    path: &str,
    branch: Option<&str>,
) -> GitResult<()> {
    let mut args = vec!["submodule", "add"];
    if let Some(b) = branch.filter(|b| !b.trim().is_empty()) {
        args.push("-b");
        args.push(b.trim());
    }
    args.push("--");
    args.push(url.trim());
    args.push(path.trim());
    write(repo, &args).network().run()?;
    Ok(())
}

pub fn submodule_init(repo: &Path, path: Option<&str>) -> GitResult<()> {
    let mut args = vec!["submodule", "init"];
    if let Some(p) = path {
        args.push("--");
        args.push(p);
    }
    write(repo, &args).run()?;
    Ok(())
}

pub fn submodule_update(
    repo: &Path,
    path: Option<&str>,
    init: bool,
    recursive: bool,
    remote: bool,
    force: bool,
) -> GitResult<()> {
    let mut args = vec!["submodule", "update"];
    if init {
        args.push("--init");
    }
    if recursive {
        args.push("--recursive");
    }
    if remote {
        args.push("--remote");
    }
    if force {
        args.push("--force");
    }
    if let Some(p) = path {
        args.push("--");
        args.push(p);
    }
    write(repo, &args).network().run()?;
    Ok(())
}

pub fn submodule_set_url(repo: &Path, path: &str, url: &str) -> GitResult<()> {
    check_name(url.trim())?;
    write(repo, &["submodule", "set-url", "--", path, url.trim()]).run()?;
    Ok(())
}

pub fn submodule_set_branch(repo: &Path, path: &str, branch: Option<&str>) -> GitResult<()> {
    let branch = branch.map(str::trim).filter(|b| !b.is_empty());
    let mut args = vec!["submodule", "set-branch"];
    if let Some(b) = branch {
        check_name(b)?;
        args.push("-b");
        args.push(b);
    } else {
        args.push("--default");
    }
    args.push("--");
    args.push(path);
    write(repo, &args).run()?;
    Ok(())
}

pub fn submodule_absorbgitdirs(repo: &Path, path: Option<&str>) -> GitResult<()> {
    let mut args = vec!["submodule", "absorbgitdirs"];
    if let Some(p) = path {
        args.push("--");
        args.push(p);
    }
    write(repo, &args).run()?;
    Ok(())
}

pub fn submodule_sync(repo: &Path, path: Option<&str>, recursive: bool) -> GitResult<()> {
    let mut args = vec!["submodule", "sync"];
    if recursive {
        args.push("--recursive");
    }
    if let Some(p) = path {
        args.push("--");
        args.push(p);
    }
    write(repo, &args).run()?;
    Ok(())
}

pub fn submodule_deinit(repo: &Path, path: &str, force: bool) -> GitResult<()> {
    let mut args = vec!["submodule", "deinit"];
    if force {
        args.push("-f");
    }
    args.push("--");
    args.push(path);
    write(repo, &args).run()?;
    Ok(())
}

/// Completely remove a submodule: deinit, `git rm -f`, and clean `.git/modules/<name>`.
pub fn submodule_remove(repo: &Path, path: &str) -> GitResult<()> {
    let name = read_gitmodules(repo)
        .get(path)
        .map(|m| m.name.clone())
        .unwrap_or_else(|| path.to_owned());
    let _ = write(repo, &["submodule", "deinit", "-f", "--", path]).run();
    write(repo, &["rm", "-f", "--", path]).run()?;
    let modules_dir = repo.join(".git").join("modules").join(&name);
    if modules_dir.exists() {
        let _ = std::fs::remove_dir_all(&modules_dir);
    }
    Ok(())
}

/// Extract `(old_sha, new_sha, dirty)` if `diff_text` represents a gitlink (`Subproject commit`) diff.
pub fn parse_subproject_diff(diff_text: &str) -> Option<(Option<String>, Option<String>, bool)> {
    let mut old_sha = None;
    let mut new_sha = None;
    let mut dirty = false;
    let mut saw_subproject = false;

    for line in diff_text.lines() {
        if let Some(rest) = line.strip_prefix("-Subproject commit ") {
            saw_subproject = true;
            let sha = rest.trim();
            if let Some(clean) = sha.strip_suffix("-dirty") {
                dirty = true;
                old_sha = Some(clean.to_owned());
            } else {
                old_sha = Some(sha.to_owned());
            }
        } else if let Some(rest) = line.strip_prefix("+Subproject commit ") {
            saw_subproject = true;
            let sha = rest.trim();
            if let Some(clean) = sha.strip_suffix("-dirty") {
                dirty = true;
                new_sha = Some(clean.to_owned());
            } else {
                new_sha = Some(sha.to_owned());
            }
        }
    }

    saw_subproject.then_some((old_sha, new_sha, dirty))
}

fn read_submodule_commits(sub_path: &Path, range: &str) -> Vec<SubmoduleCommit> {
    let Ok(out) = read(sub_path, &["log", "--format=%H\t%s", "-n", "40", range]).run() else {
        return Vec::new();
    };
    out.text()
        .lines()
        .filter_map(|line| {
            let (hash, summary) = line.split_once('\t')?;
            Some(SubmoduleCommit {
                hash: hash.to_owned(),
                summary: summary.to_owned(),
            })
        })
        .collect()
}

/// Build a rich [`SubmoduleDiff`] from a unified diff containing `Subproject commit` lines.
pub fn submodule_diff_from_text(
    repo: &Path,
    sub_rel_path: &str,
    diff_text: &str,
) -> Option<SubmoduleDiff> {
    let (old_sha, new_sha, dirty) = parse_subproject_diff(diff_text)?;
    let sub_path = repo.join(sub_rel_path);
    let initialized = sub_path.is_dir() && is_repo(&sub_path);
    let mut commits = Vec::new();
    let mut reversed = false;

    if initialized {
        if let (Some(old), Some(new)) = (&old_sha, &new_sha) {
            if old != new {
                let forward = format!("{old}..{new}");
                commits = read_submodule_commits(&sub_path, &forward);
                if commits.is_empty() {
                    let backward = format!("{new}..{old}");
                    let rev_commits = read_submodule_commits(&sub_path, &backward);
                    if !rev_commits.is_empty() {
                        reversed = true;
                        commits = rev_commits;
                    }
                }
            }
        }
    }

    Some(SubmoduleDiff {
        old_sha,
        new_sha,
        dirty,
        commits,
        reversed,
        initialized,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_submodule_status_lines() {
        let (st, hash, path, desc) =
            parse_status_line(" 0123456789abcdef0123456789abcdef01234567 libs/core (v1.2.0)")
                .unwrap();
        assert_eq!(st, SubmoduleState::Clean);
        assert_eq!(hash, "0123456789abcdef0123456789abcdef01234567");
        assert_eq!(path, "libs/core");
        assert_eq!(desc.as_deref(), Some("v1.2.0"));

        let (st2, _, path2, desc2) =
            parse_status_line("-abcdef0123456789abcdef0123456789abcdef01 deps/sub").unwrap();
        assert_eq!(st2, SubmoduleState::Uninitialized);
        assert_eq!(path2, "deps/sub");
        assert!(desc2.is_none());

        let (st3, _, path3, _) =
            parse_status_line("+abcdef0123456789abcdef0123456789abcdef01 deps/mod (heads/main)")
                .unwrap();
        assert_eq!(st3, SubmoduleState::Modified);
        assert_eq!(path3, "deps/mod");
    }

    #[test]
    fn parses_subproject_diff_variants() {
        let diff = "\
diff --git a/libs/core b/libs/core
index 1111111..2222222 160000
--- a/libs/core
+++ b/libs/core
@@ -1 +1 @@
-Subproject commit 1111111111111111111111111111111111111111
+Subproject commit 2222222222222222222222222222222222222222-dirty
";
        let (old, new, dirty) = parse_subproject_diff(diff).unwrap();
        assert_eq!(old.as_deref(), Some("1111111111111111111111111111111111111111"));
        assert_eq!(new.as_deref(), Some("2222222222222222222222222222222222222222"));
        assert!(dirty);

        assert!(parse_subproject_diff("@@ -1 +1 @@\n-foo\n+bar\n").is_none());
    }
}
