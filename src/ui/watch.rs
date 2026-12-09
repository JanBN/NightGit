//! File system watcher for the selected repository.
use notify::{EventKind, RecursiveMode, Watcher};
use std::path::{Component, Path};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;

#[derive(Default)]
struct Flags {
    files: AtomicBool,
    refs: AtomicBool,
}

/// Watches one repository; dropping it stops the watch.
pub struct RepoWatch {
    flags: Arc<Flags>,
    _stop: mpsc::Sender<()>,
}

impl RepoWatch {
    pub fn new(repo: &Path, ctx: egui::Context) -> Self {
        let flags = Arc::new(Flags::default());
        let (stop, stopped) = mpsc::channel::<()>();
        let repo = repo.to_path_buf();
        let shared = flags.clone();
        // The watcher lives on its own thread so that setup and teardown never stall the UI.
        std::thread::spawn(move || {
            // FSEvents reports real paths, so a repository behind a symlink must be resolved.
            #[cfg(target_os = "macos")]
            let root = std::fs::canonicalize(&repo).unwrap_or_else(|_| repo.clone());
            #[cfg(not(target_os = "macos"))]
            let root = repo.clone();
            let handler = move |event: notify::Result<notify::Event>| {
                let Ok(event) = event else { return };
                if matches!(event.kind, EventKind::Access(_)) {
                    return;
                }
                let mut wake = false;
                for path in &event.paths {
                    match classify(path.strip_prefix(&root).unwrap_or(path)) {
                        Some(true) => {
                            wake |= !shared.refs.swap(true, Ordering::SeqCst);
                            wake |= !shared.files.swap(true, Ordering::SeqCst);
                        }
                        Some(false) => wake |= !shared.files.swap(true, Ordering::SeqCst),
                        None => {}
                    }
                }
                // Only the first event of a burst wakes the UI.
                if wake {
                    ctx.request_repaint();
                }
            };
            let Ok(mut watcher) = notify::recommended_watcher(handler) else {
                return;
            };
            if watcher.watch(&repo, RecursiveMode::Recursive).is_ok() {
                // Blocks until the sender is dropped.
                let _ = stopped.recv();
            }
        });
        RepoWatch { flags, _stop: stop }
    }

    pub fn is_dirty(&self) -> bool {
        self.flags.files.load(Ordering::SeqCst)
    }

    /// Returns whether refs changed, and resets both flags.
    pub fn take(&self) -> bool {
        self.flags.files.store(false, Ordering::SeqCst);
        self.flags.refs.swap(false, Ordering::SeqCst)
    }
}

/// `None` = irrelevant, `Some(true)` = refs changed, `Some(false)` = files or index changed.
fn classify(relative: &Path) -> Option<bool> {
    let mut parts = relative.components().filter_map(|c| match c {
        Component::Normal(s) => s.to_str(),
        _ => None,
    });
    let first = parts.next()?;
    if matches!(
        first,
        "target" | "node_modules" | ".cargo" | "dist" | "build" | ".next" | ".turbo" | ".venv" | "__pycache__"
    ) {
        return None;
    }
    if first != ".git" {
        return Some(false);
    }
    let second = parts.next()?;
    if relative.extension().is_some_and(|e| e == "lock") {
        return None;
    }
    match second {
        "HEAD" | "refs" | "packed-refs" => Some(true),
        "index" | "MERGE_HEAD" => Some(false),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::classify;
    use std::path::Path;

    #[test]
    fn classifies_paths() {
        assert_eq!(classify(Path::new("src/main.rs")), Some(false));
        assert_eq!(classify(Path::new(".git/index")), Some(false));
        assert_eq!(classify(Path::new(".git/index.lock")), None);
        assert_eq!(classify(Path::new(".git/objects/ab/cd")), None);
        assert_eq!(classify(Path::new(".git/refs/heads/main")), Some(true));
        assert_eq!(classify(Path::new(".git/HEAD")), Some(true));
    }
}
