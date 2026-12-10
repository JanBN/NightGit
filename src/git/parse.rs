//! Parsers for machine readable git output.
use crate::model::*;

pub(super) fn status(data: &str) -> RepoStatus {
    let mut st = RepoStatus::default();
    let mut tokens = data.split('\0');
    while let Some(entry) = tokens.next() {
        let Some((tag, rest)) = entry.split_once(' ') else { continue };
        match tag {
            "#" => header(&mut st, rest),
            "?" => st.unstaged.push(change(rest, None, ChangeKind::Untracked)),
            // XY sub mH mI mW hH hI path
            "1" => {
                let mut f = rest.splitn(8, ' ');
                let xy = f.next().unwrap_or_default();
                let sub = f.next().unwrap_or_default();
                if let Some(path) = f.nth(5) {
                    if sub.starts_with('S') {
                        st.submodules.insert(path.to_string());
                    }
                    push_xy(&mut st, xy, path, None);
                }
            }
            // XY sub mH mI mW hH hI Xscore path <NUL> origPath
            "2" => {
                let mut f = rest.splitn(9, ' ');
                let xy = f.next().unwrap_or_default();
                let sub = f.next().unwrap_or_default();
                let old = tokens.next();
                if let Some(path) = f.nth(6) {
                    if sub.starts_with('S') {
                        st.submodules.insert(path.to_string());
                    }
                    push_xy(&mut st, xy, path, old);
                }
            }
            // XY sub m1 m2 m3 mW h1 h2 h3 path
            "u" => {
                let mut f = rest.splitn(10, ' ');
                let _xy = f.next().unwrap_or_default();
                let sub = f.next().unwrap_or_default();
                if let Some(path) = f.nth(7) {
                    if sub.starts_with('S') {
                        st.submodules.insert(path.to_string());
                    }
                    st.unstaged.push(change(path, None, ChangeKind::Conflicted));
                }
            }
            _ => {}
        }
    }
    if st.detached {
        st.branch = st.head.chars().take(7).collect();
    }
    st
}

fn header(st: &mut RepoStatus, line: &str) {
    let Some((key, value)) = line.split_once(' ') else { return };
    match key {
        "branch.oid" if value != "(initial)" => st.head = value.to_string(),
        "branch.head" if value == "(detached)" => st.detached = true,
        "branch.head" => st.branch = value.to_string(),
        "branch.upstream" => st.upstream = Some(value.to_string()),
        "branch.ab" => {
            for part in value.split(' ') {
                if let Some(n) = part.strip_prefix('+') {
                    st.ahead = n.parse().unwrap_or(0);
                } else if let Some(n) = part.strip_prefix('-') {
                    st.behind = n.parse().unwrap_or(0);
                }
            }
        }
        _ => {}
    }
}

fn change(path: &str, old: Option<&str>, kind: ChangeKind) -> FileChange {
    FileChange { path: path.to_string(), old_path: old.map(str::to_string), kind }
}

fn kind_of(letter: char) -> Option<ChangeKind> {
    Some(match letter {
        'M' => ChangeKind::Modified,
        'A' => ChangeKind::Added,
        'D' => ChangeKind::Deleted,
        'R' => ChangeKind::Renamed,
        'C' => ChangeKind::Copied,
        'T' => ChangeKind::TypeChanged,
        'U' => ChangeKind::Conflicted,
        _ => return None,
    })
}

fn push_xy(st: &mut RepoStatus, xy: &str, path: &str, old: Option<&str>) {
    let mut letters = xy.chars();
    for (list, letter) in [(&mut st.staged, letters.next()), (&mut st.unstaged, letters.next())] {
        if let Some(kind) = letter.and_then(kind_of) {
            let renamed = matches!(kind, ChangeKind::Renamed | ChangeKind::Copied);
            list.push(change(path, old.filter(|_| renamed), kind));
        }
    }
}

/// `--name-status -z` output.
pub(super) fn name_status(data: &str) -> Vec<FileChange> {
    let mut out = Vec::new();
    let mut tokens = data.split('\0').map(|t| t.trim_start_matches('\n')).filter(|t| !t.is_empty());
    while let Some(code) = tokens.next() {
        let Some(kind) = code.chars().next().and_then(kind_of) else { continue };
        let Some(first) = tokens.next() else { break };
        if matches!(kind, ChangeKind::Renamed | ChangeKind::Copied) {
            let Some(second) = tokens.next() else { break };
            out.push(change(second, Some(first), kind));
        } else {
            out.push(change(first, None, kind));
        }
    }
    out
}

pub(super) const LOG_FORMAT: &str = "--format=%H%x00%P%x00%aN%x00%aE%x00%ct%x00%cd%x00%D%x00%s";
const LOG_FIELDS: usize = 8;

/// Output of `git log -z` with [`LOG_FORMAT`].
pub(super) fn log(data: &str, include_remotes: bool) -> Vec<Commit> {
    let fields: Vec<&str> = data.split('\0').collect();
    fields
        .chunks_exact(LOG_FIELDS)
        .map(|f| Commit {
            hash: f[0].to_string(),
            parents: f[1].split_whitespace().map(str::to_string).collect(),
            author: f[2].to_string(),
            email: f[3].to_string(),
            timestamp: f[4].parse().unwrap_or(0),
            // "%d" is zero padded and Windows has no "%-d".
            date: f[5].trim_start_matches('0').to_string(),
            refs: decorations(f[6], include_remotes),
            subject: f[7].to_string(),
        })
        .collect()
}

/// `%D` with `--decorate=full`.
fn decorations(text: &str, include_remotes: bool) -> Vec<GitRef> {
    let mut refs: Vec<GitRef> = Vec::new();
    for item in text.split(", ").filter(|s| !s.is_empty()) {
        let (name, kind) = if let Some(branch) = item.strip_prefix("HEAD -> ") {
            (branch.strip_prefix("refs/heads/").unwrap_or(branch), RefKind::Head)
        } else if item == "HEAD" {
            ("HEAD", RefKind::Head)
        } else if let Some(tag) = item.strip_prefix("tag: ") {
            (tag.strip_prefix("refs/tags/").unwrap_or(tag), RefKind::Tag)
        } else if let Some(b) = item.strip_prefix("refs/heads/") {
            (b, RefKind::LocalBranch)
        } else if let Some(r) = item.strip_prefix("refs/remotes/") {
            if !include_remotes || r.ends_with("/HEAD") {
                continue;
            }
            (r, RefKind::RemoteBranch)
        } else if item == "refs/stash" {
            ("stash", RefKind::Stash)
        } else {
            continue;
        };
        refs.push(GitRef { name: name.to_string(), kind });
    }
    refs
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_records() {
        let data = "# branch.oid 0123456789abcdef\0# branch.head main\0# branch.upstream origin/main\0\
            # branch.ab +2 -3\x001 MM N... 100644 100644 100644 aaa bbb dir/a file.txt\0\
            2 R. N... 100644 100644 100644 aaa bbb R100 new name\0old name\0\
            u UU N... 100644 100644 100644 100644 a b c x y.txt\0? žluťoučký kůň.txt\0";
        let st = status(data);
        assert_eq!((st.branch.as_str(), st.ahead, st.behind), ("main", 2, 3));
        assert_eq!(st.upstream.as_deref(), Some("origin/main"));
        assert_eq!(st.staged.len(), 2);
        assert_eq!(st.staged[0].path, "dir/a file.txt");
        assert_eq!(st.staged[1].old_path.as_deref(), Some("old name"));
        assert_eq!(st.unstaged.len(), 3);
        assert_eq!(st.unstaged[1].kind, ChangeKind::Conflicted);
        assert_eq!(st.unstaged[1].path, "x y.txt");
        assert_eq!(st.unstaged[2].path, "žluťoučký kůň.txt");
    }

    #[test]
    fn decoration_kinds() {
        let r = decorations(
            "HEAD -> refs/heads/main, tag: refs/tags/v1, refs/remotes/origin/main, \
             refs/remotes/origin/HEAD, refs/heads/feature/x, refs/stash, refs/notes/commits",
            true,
        );
        let got: Vec<_> = r.iter().map(|r| (r.name.as_str(), r.kind)).collect();
        assert_eq!(
            got,
            [
                ("main", RefKind::Head),
                ("v1", RefKind::Tag),
                ("origin/main", RefKind::RemoteBranch),
                ("feature/x", RefKind::LocalBranch),
                ("stash", RefKind::Stash),
            ]
        );
    }
}
