//! Shared data types. Contract between git backend, graph and UI.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChangeKind {
    Modified,
    Added,
    Deleted,
    Renamed,
    Copied,
    TypeChanged,
    Untracked,
    Conflicted,
}

impl ChangeKind {
    pub fn letter(self) -> &'static str {
        match self {
            Self::Modified => "M",
            Self::Added => "A",
            Self::Deleted => "D",
            Self::Renamed => "R",
            Self::Copied => "C",
            Self::TypeChanged => "T",
            Self::Untracked => "U",
            Self::Conflicted => "!",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileChange {
    /// Path relative to the repo root, forward slashes.
    pub path: String,
    /// Source path for renames / copies.
    pub old_path: Option<String>,
    pub kind: ChangeKind,
}

#[derive(Clone, Debug, Default)]
pub struct RepoStatus {
    /// Branch name, or short hash when detached.
    pub branch: String,
    pub detached: bool,
    pub upstream: Option<String>,
    pub ahead: u32,
    pub behind: u32,
    /// Full hash of HEAD, empty in a repo without commits.
    pub head: String,
    pub staged: Vec<FileChange>,
    /// Includes untracked and conflicted files.
    pub unstaged: Vec<FileChange>,
    /// Paths that git status reported as submodules (`S...`).
    pub submodules: std::collections::HashSet<String>,
}

impl RepoStatus {
    pub fn change_count(&self) -> usize {
        self.staged.len() + self.unstaged.len()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RefKind {
    /// The checked-out local branch (or detached HEAD).
    Head,
    LocalBranch,
    RemoteBranch,
    Tag,
    Stash,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitRef {
    pub name: String,
    pub kind: RefKind,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Commit {
    pub hash: String,
    pub parents: Vec<String>,
    pub author: String,
    pub email: String,
    /// Unix seconds (committer date).
    pub timestamp: i64,
    /// Already formatted local time, e.g. "8 Dec 2026 17:02".
    pub date: String,
    pub refs: Vec<GitRef>,
    pub subject: String,
}

#[derive(Clone, Debug)]
pub struct Branch {
    pub name: String,
    pub is_remote: bool,
    pub is_current: bool,
}

#[derive(Clone, Debug)]
pub struct LogOptions {
    pub max_count: usize,
    /// None = all branches.
    pub branch: Option<String>,
    /// Show only commits reachable from HEAD (overrides `branch`).
    pub current_branch: bool,
    pub include_remotes: bool,
    pub author: Option<String>,
}

impl Default for LogOptions {
    fn default() -> Self {
        Self {
            max_count: 500,
            branch: None,
            current_branch: false,
            include_remotes: true,
            author: None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResetMode {
    Soft,
    Mixed,
    Hard,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SignatureKind {
    #[default]
    None,
    Good,
    Bad,
    Unknown,
    Expired,
    Revoked,
    Error,
}

impl SignatureKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::None => "Unsigned",
            Self::Good => "Verified",
            Self::Bad => "Bad signature",
            Self::Unknown => "Unverified (unknown trust)",
            Self::Expired => "Expired signature",
            Self::Revoked => "Revoked key",
            Self::Error => "Cannot verify",
        }
    }

    pub fn is_signed(self) -> bool {
        !matches!(self, Self::None)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CommitSignature {
    pub kind: SignatureKind,
    pub signer: String,
    pub key_id: String,
    pub fingerprint: String,
    /// "ssh", "openpgp", or empty when unknown.
    pub format: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SigningConfig {
    pub gpgsign: bool,
    pub format: String,
    pub signing_key: String,
}
