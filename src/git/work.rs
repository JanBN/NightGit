//! What is left unfinished in a repository: local commits that were never
//! pushed, branches that exist only here, and stashes.
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unfinished {
    /// Has commits the upstream lacks.
    Unpushed(u32),
    /// Never published, and not merged anywhere yet.
    NoUpstream,
    /// The remote branch was deleted but this one still has commits of its own.
    Gone,
}

#[derive(Clone, Debug)]
pub struct WorkBranch {
    pub name: String,
    pub kind: Unfinished,
    pub is_current: bool,
    /// Last commit.
    pub timestamp: i64,
    pub subject: String,
}

#[derive(Clone, Debug, Default)]
pub struct WorkSummary {
    pub branches: Vec<WorkBranch>,
    pub stashes: usize,
}

pub fn work_summary(repo: &Path) -> GitResult<WorkSummary> {
    let all = branch_details(repo)?;
    let has_remote = all.iter().any(|b| b.is_remote);
    let mut branches = Vec::new();
    for b in all.into_iter().filter(|b| !b.is_remote) {
        let kind = match (&b.upstream, b.gone) {
            (Some(_), true) if !b.merged => Some(Unfinished::Gone),
            (Some(_), false) if b.ahead > 0 => Some(Unfinished::Unpushed(b.ahead)),
            // A repository without any remote has nothing to publish to.
            (None, _) if has_remote && (b.is_current || !b.merged) => Some(Unfinished::NoUpstream),
            _ => None,
        };
        if let Some(kind) = kind {
            branches.push(WorkBranch {
                name: b.name,
                kind,
                is_current: b.is_current,
                timestamp: b.timestamp,
                subject: b.subject,
            });
        }
    }
    // Newest work first.
    branches.sort_by_key(|b| std::cmp::Reverse(b.timestamp));
    Ok(WorkSummary { branches, stashes: stashes(repo)?.len() })
}
