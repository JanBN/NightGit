//! Whole file contents of both sides of a diff, for side-by-side views.
// Not all of it is wired into the UI yet.
#![allow(dead_code)]

use super::cmd::read;
use super::*;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DiffSource {
    /// Index against the work tree (for conflicts: "ours" against the work tree).
    WorkTree,
    /// HEAD against the index.
    Staged,
    /// HEAD's first parent against the index (while amending).
    StagedAmend,
    /// First parent against this commit (also a stash).
    Commit(String),
    /// Two revisions, e.g. from [`compare`].
    Range(String, String),
}

#[derive(Clone, Debug, Default)]
pub struct FileContents {
    /// None where the file does not exist on that side.
    pub old: Option<Vec<u8>>,
    pub new: Option<Vec<u8>>,
    pub binary: bool,
}

/// `rev:path` with line ending filters applied, None if there is no such file.
fn show(repo: &Path, rev: &str, path: &str) -> GitResult<Option<Vec<u8>>> {
    let spec = format!("{rev}:{path}");
    let out = read(repo, &["cat-file", "--filters", &spec]).output()?;
    Ok((out.code == 0).then_some(out.stdout))
}

pub fn file_contents(
    repo: &Path,
    change: &FileChange,
    source: &DiffSource,
) -> GitResult<FileContents> {
    let path = change.path.as_str();
    let old_path = change.old_path.as_deref().unwrap_or(path);
    let (old, new) = match source {
        DiffSource::WorkTree => {
            let old = match change.kind {
                ChangeKind::Untracked => None,
                ChangeKind::Conflicted => show(repo, ":2", path)?,
                _ => show(repo, ":0", old_path)?,
            };
            (old, std::fs::read(repo.join(path)).ok())
        }
        DiffSource::Staged => (show(repo, "HEAD", old_path)?, show(repo, ":0", path)?),
        DiffSource::StagedAmend => {
            let old = match amend_base(repo)? {
                Some(base) if base != EMPTY_TREE => show(repo, &base, old_path)?,
                _ => None,
            };
            (old, show(repo, ":0", path)?)
        }
        DiffSource::Commit(hash) => {
            check_name(hash)?;
            (show(repo, &format!("{hash}^1"), old_path)?, show(repo, hash, path)?)
        }
        DiffSource::Range(from, to) => {
            check_name(from)?;
            check_name(to)?;
            (show(repo, from, old_path)?, show(repo, to, path)?)
        }
    };
    let binary = [&old, &new]
        .into_iter()
        .flatten()
        .any(|d| d[..d.len().min(8000)].contains(&0));
    Ok(FileContents { old, new, binary })
}
