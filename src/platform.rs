//! Small differences between operating systems.

use std::path::{Path, PathBuf};
use std::process::Command;

pub const MAC: bool = cfg!(target_os = "macos");

pub trait CommandNoWindow {
    /// Keep a console window from flashing up on Windows; does nothing elsewhere.
    fn no_window(&mut self) -> &mut Self;
}

impl CommandNoWindow for Command {
    fn no_window(&mut self) -> &mut Self {
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            self.creation_flags(CREATE_NO_WINDOW);
        }
        self
    }
}

/// `mac` on macOS, `other` elsewhere.
pub const fn pick(other: &'static str, mac: &'static str) -> &'static str {
    if MAC { mac } else { other }
}

/// Where access tokens are kept.
pub const CREDENTIAL_STORE: &str = pick("Windows Credential Manager", "macOS Keychain");

/// Menu text for revealing a path in the system file manager.
pub const REVEAL: &str = pick("Reveal in File Explorer", "Reveal in Finder");

/// "Ctrl+Click" on Windows; on macOS Ctrl+Click is a right click, so it is Cmd+Click.
pub const CLICK: &str = pick("Ctrl+Click", "Cmd+Click");

/// Rewrites key names written for Windows ("Ctrl+", "Alt+") for display on macOS.
pub fn keys(text: &str) -> String {
    if MAC { text.replace("Ctrl", "Cmd").replace("Alt+", "Option+") } else { text.to_owned() }
}

/// Expands a leading `~` to the home folder (macOS only; Windows has no such convention).
pub fn expand_home(text: &str) -> PathBuf {
    if MAC
        && let Some(home) = std::env::var_os("HOME").filter(|h| !h.is_empty())
    {
        if text == "~" {
            return PathBuf::from(home);
        }
        if let Some(rest) = text.strip_prefix("~/") {
            return Path::new(&home).join(rest);
        }
    }
    PathBuf::from(text)
}

/// A .app started from Finder or the Dock gets PATH=/usr/bin:/bin:/usr/sbin:/sbin, so
/// Homebrew tools are not found. Ask the login shell for its PATH and add the usual folders.
/// Must run before any thread exists (it changes the environment).
#[cfg(target_os = "macos")]
pub fn extend_path() {
    use std::io::IsTerminal;
    let current = std::env::var("PATH").unwrap_or_default();
    // Started from a terminal: the PATH is already the user's own.
    let shell = if std::io::stdin().is_terminal() { None } else { login_shell_path() };
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let merged = merge_path(shell.as_deref(), &current, home.as_deref());
    if merged != current {
        // SAFETY: called first in main, before any other thread is started.
        unsafe { std::env::set_var("PATH", merged) };
    }
}

#[cfg(target_os = "macos")]
fn login_shell_path() -> Option<String> {
    use std::process::Stdio;
    use std::time::{Duration, Instant};
    use std::os::unix::process::CommandExt;
    const MARK: &str = "__NIGHTGIT_PATH__";
    let shell = std::env::var_os("SHELL").filter(|s| !s.is_empty()).unwrap_or("/bin/zsh".into());
    // A file instead of a pipe: no reader thread, and a stuck shell cannot block us.
    let out = std::env::temp_dir().join(format!("nightgit-path-{}", std::process::id()));
    let file = std::fs::File::create(&out).ok()?;
    let script = format!("/bin/echo {MARK}; /usr/bin/printenv PATH; /bin/echo {MARK}");
    let child = Command::new(shell)
        .args(["-ilc", &script])
        .stdin(Stdio::null())
        .stdout(file)
        .stderr(Stdio::null())
        .process_group(0)
        .spawn();
    let result = child.ok().and_then(|mut child| {
        let start = Instant::now();
        let ok = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status.success(),
                Ok(None) if start.elapsed() < Duration::from_secs(3) => {
                    std::thread::sleep(Duration::from_millis(20));
                }
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break false;
                }
            }
        };
        if ok { std::fs::read_to_string(&out).ok() } else { None }
    });
    let _ = std::fs::remove_file(&out);
    let text = result?;
    let inner = text.split(MARK).nth(1)?.trim();
    (!inner.is_empty()).then(|| inner.to_owned())
}

#[cfg(target_os = "macos")]
fn merge_path(shell: Option<&str>, current: &str, home: Option<&Path>) -> String {
    let mut dirs: Vec<PathBuf> = Vec::new();
    let mut add = |dir: PathBuf| {
        if !dir.as_os_str().is_empty() && !dirs.contains(&dir) {
            dirs.push(dir);
        }
    };
    for list in shell.into_iter().chain([current]) {
        std::env::split_paths(list).for_each(&mut add);
    }
    for dir in ["/opt/homebrew/bin", "/usr/local/bin"] {
        add(dir.into());
    }
    if let Some(home) = home {
        add(home.join(".local/bin"));
    }
    std::env::join_paths(dirs)
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|_| current.to_owned())
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    #[test]
    fn path_is_merged_without_duplicates() {
        let merged = merge_path(
            Some("/opt/homebrew/bin:/usr/bin:/x"),
            "/usr/bin:/bin",
            Some(Path::new("/Users/u")),
        );
        assert_eq!(
            merged,
            "/opt/homebrew/bin:/usr/bin:/x:/bin:/usr/local/bin:/Users/u/.local/bin"
        );
        assert_eq!(
            merge_path(None, "/usr/bin", None),
            "/usr/bin:/opt/homebrew/bin:/usr/local/bin"
        );
    }
}
