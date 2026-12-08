//! Persisted user settings (%APPDATA%\RustGit\config.json).
use serde::{Deserialize, Serialize};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum RepoSort {
    #[default]
    NameAsc,
    NameDesc,
    PendingWork,
    Branch,
    Manual,
}

impl RepoSort {
    pub const ALL: [RepoSort; 5] = [
        RepoSort::NameAsc,
        RepoSort::NameDesc,
        RepoSort::PendingWork,
        RepoSort::Branch,
        RepoSort::Manual,
    ];

    pub fn label(self) -> &'static str {
        match self {
            RepoSort::NameAsc => "Name (A to Z)",
            RepoSort::NameDesc => "Name (Z to A)",
            RepoSort::PendingWork => "Pending changes",
            RepoSort::Branch => "Branch name",
            RepoSort::Manual => "Manual order",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RepoGroup {
    pub id: String,
    pub name: String,
    pub parent_id: Option<String>,
    pub collapsed: bool,
    pub order: i64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct RepoEntry {
    pub path: PathBuf,
    pub favorite: bool,
    pub group_id: Option<String>,
    pub order: i64,
    pub worktrees_collapsed: bool,
}

fn default_true() -> bool {
    true
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub repos: Vec<RepoEntry>,
    pub repo_groups: Vec<RepoGroup>,
    pub repo_sort: RepoSort,
    pub favorites_collapsed: bool,
    pub selected: Option<PathBuf>,
    pub dark_mode: bool,
    /// Source Control lists changed files flat instead of as a folder tree.
    pub flat_changes: bool,
    #[serde(default = "default_true")]
    pub show_repos: bool,
    #[serde(default = "default_true")]
    pub show_scm: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            repos: Vec::new(),
            repo_groups: Vec::new(),
            repo_sort: RepoSort::default(),
            favorites_collapsed: false,
            selected: None,
            dark_mode: false,
            flat_changes: false,
            show_repos: true,
            show_scm: true,
        }
    }
}

const FILE: &str = "config.json";

/// `RUSTGIT_CONFIG_DIR` overrides the default location.
pub(crate) fn config_dir() -> Option<PathBuf> {
    let var = |name| std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from);
    var("RUSTGIT_CONFIG_DIR").or_else(|| Some(var("APPDATA")?.join("RustGit")))
}

impl Config {
    pub fn create_group(&mut self, name: String, parent_id: Option<String>) -> String {
        let mut n = self.repo_groups.len() + 1;
        let id = loop {
            let candidate = format!("g{n}");
            if !self.repo_groups.iter().any(|g| g.id == candidate) {
                break candidate;
            }
            n += 1;
        };
        let next_order = self
            .repo_groups
            .iter()
            .filter(|g| g.parent_id == parent_id)
            .map(|g| g.order)
            .max()
            .unwrap_or(-1)
            + 1;
        self.repo_groups.push(RepoGroup {
            id: id.clone(),
            name,
            parent_id,
            collapsed: false,
            order: next_order,
        });
        id
    }

    pub fn rename_group(&mut self, id: &str, name: String) {
        if let Some(group) = self.repo_groups.iter_mut().find(|g| g.id == id) {
            group.name = name;
        }
    }

    /// Delete a group, promoting its direct subgroups and repositories to its parent.
    pub fn delete_group(&mut self, id: &str) {
        let Some(pos) = self.repo_groups.iter().position(|g| g.id == id) else {
            return;
        };
        let parent_id = self.repo_groups[pos].parent_id.clone();
        self.repo_groups.remove(pos);
        for group in &mut self.repo_groups {
            if group.parent_id.as_deref() == Some(id) {
                group.parent_id = parent_id.clone();
            }
        }
        for repo in &mut self.repos {
            if repo.group_id.as_deref() == Some(id) {
                repo.group_id = parent_id.clone();
            }
        }
    }

    /// Returns true if `candidate_id` is `ancestor_id` or nested inside it.
    pub fn is_group_descendant(&self, candidate_id: &str, ancestor_id: &str) -> bool {
        let mut current = Some(candidate_id);
        let mut hops = 0;
        while let Some(id) = current {
            if id == ancestor_id {
                return true;
            }
            hops += 1;
            if hops > self.repo_groups.len() {
                break;
            }
            current = self
                .repo_groups
                .iter()
                .find(|g| g.id == id)
                .and_then(|g| g.parent_id.as_deref());
        }
        false
    }

    pub fn move_group(&mut self, id: &str, new_parent_id: Option<String>) -> bool {
        if let Some(parent) = new_parent_id.as_deref()
            && self.is_group_descendant(parent, id)
        {
            return false;
        }
        let next_order = self
            .repo_groups
            .iter()
            .filter(|g| g.parent_id == new_parent_id && g.id != id)
            .map(|g| g.order)
            .max()
            .unwrap_or(-1)
            + 1;
        if let Some(group) = self.repo_groups.iter_mut().find(|g| g.id == id) {
            group.parent_id = new_parent_id;
            group.order = next_order;
            true
        } else {
            false
        }
    }

    /// Never fails: a missing or unreadable file gives the defaults.
    pub fn load() -> Self {
        config_dir().map(|d| Self::load_from(&d)).unwrap_or_default()
    }

    pub fn save(&self) -> Result<(), String> {
        let dir = config_dir().ok_or("APPDATA is not set")?;
        self.save_to(&dir)
    }

    fn load_from(dir: &Path) -> Self {
        let path = dir.join(FILE);
        let Ok(data) = std::fs::read(&path) else { return Self::default() };
        Self::parse(&data).unwrap_or_else(|| {
            let _ = back_up(&path);
            Self::default()
        })
    }

    fn parse(data: &[u8]) -> Option<Self> {
        // Editors on Windows like to add a BOM.
        let data = data.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(data);
        serde_json::from_slice(data).ok()
    }

    fn save_to(&self, dir: &Path) -> Result<(), String> {
        let fail = |what: &str, e: std::io::Error| format!("Cannot {what} the settings: {e}");
        std::fs::create_dir_all(dir).map_err(|e| fail("create the folder for", e))?;
        let path = dir.join(FILE);

        // Never destroy a file we cannot understand (e.g. a hand edit with a typo).
        match std::fs::read(&path) {
            Ok(old) if Self::parse(&old).is_none() => {
                back_up(&path).map_err(|e| fail("back up", e))?;
            }
            Ok(_) => {}
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(e) => return Err(fail("read", e)),
        }

        let json = serde_json::to_vec_pretty(self).map_err(|e| e.to_string())?;
        // Write a sibling file and rename over: readers see old or new, never half.
        let tmp = dir.join(format!("{FILE}.{}.tmp", std::process::id()));
        let written = std::fs::File::create(&tmp)
            .and_then(|mut f| f.write_all(&json).and_then(|()| f.sync_all()));
        if let Err(e) = written {
            let _ = std::fs::remove_file(&tmp);
            return Err(fail("write", e));
        }
        let mut attempt = 0;
        loop {
            match std::fs::rename(&tmp, &path) {
                Ok(()) => return Ok(()),
                // Virus scanners and indexers hold files open for a moment.
                Err(_) if attempt < 5 => {
                    attempt += 1;
                    std::thread::sleep(Duration::from_millis(20 * attempt));
                }
                Err(e) => {
                    let _ = std::fs::remove_file(&tmp);
                    return Err(fail("save", e));
                }
            }
        }
    }
}

/// Copy a corrupt file aside, keeping earlier backups.
fn back_up(path: &Path) -> std::io::Result<()> {
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis());
    std::fs::copy(path, path.with_extension(format!("json.corrupt-{stamp}"))).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_corrupt_file() {
        let base = std::env::var_os("RUSTGIT_TEST_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        let dir = base.join(format!("rg config ž {}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);

        assert!(Config::load_from(&dir).repos.is_empty());
        let mut c = Config { dark_mode: true, ..Default::default() };
        c.repos.push(RepoEntry {
            path: PathBuf::from(r"C:\práca & hry\repo"),
            favorite: true,
            ..Default::default()
        });
        c.save_to(&dir).unwrap();
        c.save_to(&dir).unwrap(); // replaces an existing file
        let back = Config::load_from(&dir);
        assert!(back.dark_mode && back.repos[0].favorite);
        assert_eq!(back.repos[0].path, c.repos[0].path);

        let backups = || {
            std::fs::read_dir(&dir)
                .unwrap()
                .flatten()
                .filter(|e| e.file_name().to_string_lossy().contains("corrupt"))
                .count()
        };
        std::fs::write(dir.join(FILE), "{ not json").unwrap();
        assert!(Config::load_from(&dir).repos.is_empty());
        assert_eq!(backups(), 1);
        std::thread::sleep(Duration::from_millis(5));
        c.save_to(&dir).unwrap();
        assert_eq!(backups(), 2);
        assert_eq!(Config::load_from(&dir).repos.len(), 1);

        std::fs::write(dir.join(FILE), "\u{feff}{\"dark_mode\":true}").unwrap();
        assert!(Config::load_from(&dir).dark_mode);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn groups_nesting_cycle_guard_and_delete() {
        let mut c = Config::default();
        let work = c.create_group("Work".into(), None);
        let backend = c.create_group("Backend".into(), Some(work.clone()));
        let api = c.create_group("API".into(), Some(backend.clone()));

        c.repos.push(RepoEntry {
            path: PathBuf::from(r"C:\repos\svc"),
            group_id: Some(backend.clone()),
            ..Default::default()
        });

        // Cannot move a group into itself or its own descendant.
        assert!(!c.move_group(&work, Some(work.clone())));
        assert!(!c.move_group(&work, Some(api.clone())));
        assert!(c.is_group_descendant(&api, &work));

        // Deleting a middle group promotes its child group and repo to its parent.
        c.delete_group(&backend);
        assert_eq!(c.repo_groups.len(), 2);
        let api_group = c.repo_groups.iter().find(|g| g.id == api).unwrap();
        assert_eq!(api_group.parent_id.as_deref(), Some(work.as_str()));
        assert_eq!(c.repos[0].group_id.as_deref(), Some(work.as_str()));

        // Round-trip serialization preserves groups and sort mode.
        c.repo_sort = RepoSort::Manual;
        let json = serde_json::to_string(&c).unwrap();
        let back: Config = serde_json::from_str(&json).unwrap();
        assert_eq!(back.repo_sort, RepoSort::Manual);
        assert_eq!(back.repo_groups.len(), 2);
    }
}
