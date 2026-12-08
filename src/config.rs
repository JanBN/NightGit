//! Persisted user settings (%APPDATA%\RustGit\config.json).
use serde::{Deserialize, Serialize};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct RepoEntry {
    pub path: PathBuf,
    pub favorite: bool,
}

fn default_true() -> bool {
    true
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub repos: Vec<RepoEntry>,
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
        c.repos.push(RepoEntry { path: PathBuf::from(r"C:\práca & hry\repo"), favorite: true });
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
}
