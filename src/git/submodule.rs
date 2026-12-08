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
        });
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
    if let Some(p) = path {
        args.push("--");
        args.push(p);
    }
    write(repo, &args).network().run()?;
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
}
