//! Inspecting and resolving merge conflicts.
// Not all of it is wired into the UI yet.
#![allow(dead_code)]

use super::cmd::{read, write};
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConflictKind {
    BothModified,
    BothAdded,
    BothDeleted,
    AddedByUs,
    AddedByThem,
    DeletedByUs,
    DeletedByThem,
}

impl ConflictKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::BothModified => "both modified",
            Self::BothAdded => "both added",
            Self::BothDeleted => "both deleted",
            Self::AddedByUs => "added by us",
            Self::AddedByThem => "added by them",
            Self::DeletedByUs => "deleted by us",
            Self::DeletedByThem => "deleted by them",
        }
    }
}

#[derive(Clone, Debug)]
pub struct ConflictFile {
    pub path: String,
    pub kind: ConflictKind,
    /// No line-by-line merge: offer only whole-file choices.
    pub binary: bool,
    pub submodule: bool,
    pub has_base: bool,
    pub has_ours: bool,
    pub has_theirs: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Ours,
    Theirs,
}

/// Index entry of one side: (mode, hash).
type Stage = Option<(String, String)>;

/// Unmerged index entries: path and stages base / ours / theirs.
fn unmerged(repo: &Path, path: Option<&str>) -> GitResult<Vec<(String, [Stage; 3])>> {
    let mut git = read(repo, &["--literal-pathspecs", "ls-files", "-u", "-z", "--"]);
    if let Some(p) = path {
        git = git.args(&[p]);
    }
    let mut files: Vec<(String, [Stage; 3])> = Vec::new();
    for record in git.run()?.text().split('\0') {
        let Some((info, file)) = record.split_once('\t') else { continue };
        let mut f = info.split(' ');
        let (Some(mode), Some(hash), Some(stage)) = (f.next(), f.next(), f.next()) else {
            continue;
        };
        let Some(i @ 0..=2) = stage.parse::<usize>().ok().and_then(|s| s.checked_sub(1)) else {
            continue;
        };
        if files.last().is_none_or(|(p, _)| p != file) {
            files.push((file.to_string(), Default::default()));
        }
        if let Some((_, stages)) = files.last_mut() {
            stages[i] = Some((mode.to_string(), hash.to_string()));
        }
    }
    Ok(files)
}

fn looks_binary(data: &[u8]) -> bool {
    data[..data.len().min(8000)].contains(&0)
}

/// Content of one side as it would be checked out (line ending filters applied).
fn blob(repo: &Path, stage: usize, path: &str) -> GitResult<Vec<u8>> {
    let spec = format!(":{stage}:{path}");
    Ok(read(repo, &["cat-file", "--filters", &spec]).run()?.stdout)
}

pub fn conflicts(repo: &Path) -> GitResult<Vec<ConflictFile>> {
    let mut out = Vec::new();
    for (path, [base, ours, theirs]) in unmerged(repo, None)? {
        use ConflictKind::*;
        let kind = match (base.is_some(), ours.is_some(), theirs.is_some()) {
            (true, true, true) => BothModified,
            (false, true, true) => BothAdded,
            (true, false, false) => BothDeleted,
            (false, true, false) => AddedByUs,
            (false, false, true) => AddedByThem,
            (true, false, true) => DeletedByUs,
            (true, true, false) => DeletedByThem,
            (false, false, false) => continue,
        };
        let submodule = [&base, &ours, &theirs].iter().any(|s| matches!(s, Some((m, _)) if m == "160000"));
        // git leaves a binary conflict as one side's file, so looking at what
        // is there is enough.
        let binary = submodule
            || match std::fs::read(repo.join(&path)) {
                Ok(data) => looks_binary(&data),
                Err(_) => {
                    let stage = if ours.is_some() { 2 } else if theirs.is_some() { 3 } else { 1 };
                    blob(repo, stage, &path).is_ok_and(|d| looks_binary(&d))
                }
            };
        out.push(ConflictFile {
            path,
            kind,
            binary,
            submodule,
            has_base: base.is_some(),
            has_ours: ours.is_some(),
            has_theirs: theirs.is_some(),
        });
    }
    Ok(out)
}

#[derive(Clone, Debug, Default)]
pub struct ConflictVersions {
    pub base: Option<Vec<u8>>,
    pub ours: Option<Vec<u8>>,
    pub theirs: Option<Vec<u8>>,
    /// The file in the work tree (usually with conflict markers).
    pub working: Option<Vec<u8>>,
}

pub fn conflict_versions(repo: &Path, path: &str) -> GitResult<ConflictVersions> {
    let stages = unmerged(repo, Some(path))?.pop().map(|(_, s)| s).unwrap_or_default();
    let get = |i: usize| stages[i].as_ref().and_then(|_| blob(repo, i + 1, path).ok());
    Ok(ConflictVersions {
        base: get(0),
        ours: get(1),
        theirs: get(2),
        working: std::fs::read(repo.join(path)).ok(),
    })
}

/// One conflicted region. All texts keep their original line endings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConflictHunk {
    pub ours: String,
    /// Only with diff3 / zdiff3 style markers (see [`restore_conflict`]).
    pub base: Option<String>,
    pub theirs: String,
    /// Text git wrote after the opening / closing marker.
    pub ours_label: String,
    pub theirs_label: String,
    /// The whole region including markers.
    pub raw: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Segment {
    Text(String),
    Conflict(ConflictHunk),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Resolution {
    /// Leave the markers in place.
    Unresolved,
    Ours,
    Theirs,
    Base,
    /// Ours followed by theirs.
    Both,
    BothTheirsFirst,
    /// Typed by the user; line endings are converted to the file's.
    Custom(String),
}

#[derive(Clone, Debug)]
pub struct ConflictDocument {
    pub segments: Vec<Segment>,
    /// The file starts with a UTF-8 byte order mark.
    pub bom: bool,
    pub crlf: bool,
    /// The respective version has no newline at the end of the file.
    pub ours_no_eol: bool,
    pub theirs_no_eol: bool,
}

const BOM: char = '\u{feff}';
const MARKER: usize = 7;

/// The label if `line` is a conflict marker made of `c`.
fn marker(line: &str, c: char) -> Option<&str> {
    let line = line.trim_end_matches(['\r', '\n']);
    let run: String = std::iter::repeat_n(c, MARKER).collect();
    let rest = line.strip_prefix(&run)?;
    if rest.is_empty() { Some("") } else { rest.strip_prefix(' ') }
}

/// Whether `text` still contains conflict markers.
pub fn has_conflict_markers(text: &str) -> bool {
    parse_conflicts(text).hunk_count() > 0
        || text.lines().any(|l| marker(l, '<').is_some() || marker(l, '>').is_some())
}

pub fn parse_conflicts(text: &str) -> ConflictDocument {
    let bom = text.starts_with(BOM);
    let text = text.strip_prefix(BOM).unwrap_or(text);

    #[derive(PartialEq)]
    enum At {
        Outside,
        Ours,
        Base,
        Theirs,
    }
    let mut at = At::Outside;
    let mut segments = Vec::new();
    let mut plain = String::new();
    let empty = || ConflictHunk {
        ours: String::new(),
        base: None,
        theirs: String::new(),
        ours_label: String::new(),
        theirs_label: String::new(),
        raw: String::new(),
    };
    let mut hunk = empty();

    for line in text.split_inclusive('\n') {
        if let Some(label) = marker(line, '<') {
            // An unfinished region before this one was ordinary text.
            plain.push_str(&hunk.raw);
            hunk = empty();
            hunk.ours_label = label.to_string();
            hunk.raw.push_str(line);
            at = At::Ours;
            continue;
        }
        if at == At::Outside {
            plain.push_str(line);
            continue;
        }
        hunk.raw.push_str(line);
        let separator = marker(line, '=') == Some("");
        match at {
            At::Ours if marker(line, '|').is_some() => {
                hunk.base = Some(String::new());
                at = At::Base;
            }
            At::Ours | At::Base if separator => at = At::Theirs,
            At::Ours => hunk.ours.push_str(line),
            At::Base => hunk.base.get_or_insert_default().push_str(line),
            At::Theirs => match marker(line, '>') {
                Some(label) => {
                    hunk.theirs_label = label.to_string();
                    if !plain.is_empty() {
                        segments.push(Segment::Text(std::mem::take(&mut plain)));
                    }
                    segments.push(Segment::Conflict(std::mem::replace(&mut hunk, empty())));
                    at = At::Outside;
                }
                None => hunk.theirs.push_str(line),
            },
            At::Outside => {}
        }
    }
    plain.push_str(&hunk.raw);
    if !plain.is_empty() {
        segments.push(Segment::Text(plain));
    }
    // A conflict on the first line carries the BOM inside its sides; lift it out
    // so that every kind of resolution keeps it.
    let mut bom = bom;
    if let Some(Segment::Conflict(first)) = segments.first_mut() {
        for side in [Some(&mut first.ours), Some(&mut first.theirs), first.base.as_mut()]
            .into_iter()
            .flatten()
        {
            if side.starts_with(BOM) {
                side.remove(0);
                bom = true;
            }
        }
    }
    let crlf = text.matches("\r\n").count() * 2 > text.matches('\n').count();
    ConflictDocument { segments, bom, crlf, ours_no_eol: false, theirs_no_eol: false }
}

fn trim_eol(s: &mut String) {
    if s.ends_with('\n') {
        s.pop();
        if s.ends_with('\r') {
            s.pop();
        }
    }
}

impl ConflictDocument {
    pub fn hunks(&self) -> impl Iterator<Item = &ConflictHunk> {
        self.segments.iter().filter_map(|s| match s {
            Segment::Conflict(h) => Some(h),
            Segment::Text(_) => None,
        })
    }

    pub fn hunk_count(&self) -> usize {
        self.hunks().count()
    }

    /// The file text with `choices[i]` applied to the i-th conflict. Missing
    /// choices count as [`Resolution::Unresolved`].
    pub fn resolve(&self, choices: &[Resolution]) -> String {
        let eol = if self.crlf { "\r\n" } else { "\n" };
        let mut out = String::new();
        let mut index = 0;
        for (position, segment) in self.segments.iter().enumerate() {
            let hunk = match segment {
                Segment::Text(t) => {
                    out.push_str(t);
                    continue;
                }
                Segment::Conflict(h) => h,
            };
            let choice = choices.get(index).unwrap_or(&Resolution::Unresolved);
            index += 1;
            let (mut text, no_eol) = match choice {
                Resolution::Unresolved => {
                    out.push_str(&hunk.raw);
                    continue;
                }
                Resolution::Ours => (hunk.ours.clone(), self.ours_no_eol),
                Resolution::Theirs => (hunk.theirs.clone(), self.theirs_no_eol),
                Resolution::Base => (hunk.base.clone().unwrap_or_default(), false),
                Resolution::Both => (format!("{}{}", hunk.ours, hunk.theirs), self.theirs_no_eol),
                Resolution::BothTheirsFirst => {
                    (format!("{}{}", hunk.theirs, hunk.ours), self.ours_no_eol)
                }
                Resolution::Custom(custom) => {
                    let mut t = custom.replace("\r\n", "\n").replace('\n', eol);
                    if !t.is_empty() && !t.ends_with('\n') {
                        t.push_str(eol);
                    }
                    (t, self.ours_no_eol && self.theirs_no_eol)
                }
            };
            // The markers force a newline that the file itself may not have.
            if no_eol && position + 1 == self.segments.len() {
                trim_eol(&mut text);
            }
            out.push_str(&text);
        }
        // An untouched first conflict still has its own BOM after the marker.
        if self.bom && !out.is_empty() && !out.starts_with("<<<<<<<") {
            out.insert(0, BOM);
        }
        out
    }
}

/// Read and parse the conflicted file. Fails for binary and non UTF-8 files,
/// which could not be written back unchanged.
pub fn load_conflict(repo: &Path, path: &str) -> GitResult<ConflictDocument> {
    let data = std::fs::read(repo.join(path)).map_err(|e| format!("Cannot read {path}: {e}"))?;
    if looks_binary(&data) {
        return Err(format!("{path} is a binary file; choose one side."));
    }
    let text = String::from_utf8(data)
        .map_err(|_| format!("{path} is not UTF-8; choose one side or edit it elsewhere."))?;
    let mut doc = parse_conflicts(&text);
    let versions = conflict_versions(repo, path)?;
    let no_eol = |v: &Option<Vec<u8>>| v.as_ref().is_some_and(|d| !d.is_empty() && !d.ends_with(b"\n"));
    doc.ours_no_eol = no_eol(&versions.ours);
    doc.theirs_no_eol = no_eol(&versions.theirs);
    Ok(doc)
}

/// Mark the file as resolved with whatever is in the work tree now.
pub fn mark_resolved(repo: &Path, path: &str) -> GitResult<()> {
    let paths = [path.to_string()];
    if repo.join(path).exists() {
        stage(repo, &paths)
    } else {
        with_paths(repo, &["rm", "-q", "--cached", "--ignore-unmatch"], &paths)
    }
}

/// Write `text` to the file and stage it. Check [`has_conflict_markers`] first
/// if leftovers should be refused.
pub fn resolve_with_text(repo: &Path, path: &str, text: &str) -> GitResult<()> {
    std::fs::write(repo.join(path), text).map_err(|e| format!("Cannot write {path}: {e}"))?;
    mark_resolved(repo, path)
}

/// Resolve a whole file with one side. If that side deleted the file, it is
/// removed. Works for binary files and submodules.
pub fn take_side(repo: &Path, path: &str, side: Side) -> GitResult<()> {
    let Some((_, stages)) = unmerged(repo, Some(path))?.pop() else {
        return Err(format!("{path} is not in conflict."));
    };
    let (index, flag) = match side {
        Side::Ours => (1, "--ours"),
        Side::Theirs => (2, "--theirs"),
    };
    let paths = [path.to_string()];
    match &stages[index] {
        None => remove_conflicted(repo, path),
        Some((mode, hash)) if mode == "160000" => {
            let info = format!("{mode},{hash},{path}");
            write(repo, &["update-index", "--cacheinfo", &info]).run()?;
            Ok(())
        }
        Some(_) => {
            with_paths(repo, &["checkout", "-q", flag], &paths)?;
            stage(repo, &paths)
        }
    }
}

/// Resolve by deleting the file.
pub fn remove_conflicted(repo: &Path, path: &str) -> GitResult<()> {
    with_paths(repo, &["rm", "-q", "-f", "--ignore-unmatch"], &[path.to_string()])
}

/// Recreate the conflict markers, discarding edits (also after the file was
/// already marked resolved). With `diff3` the common ancestor is included.
pub fn restore_conflict(repo: &Path, path: &str, diff3: bool) -> GitResult<()> {
    let style = if diff3 { "--conflict=diff3" } else { "--conflict=merge" };
    write(repo, &["--literal-pathspecs", "checkout", "-q", style, "--", path]).run()?;
    Ok(())
}

/// Those of `paths` whose work tree file still contains conflict markers.
pub fn files_with_markers(repo: &Path, paths: &[String]) -> Vec<String> {
    paths
        .iter()
        .filter(|p| {
            std::fs::read(repo.join(p.as_str()))
                .is_ok_and(|d| !looks_binary(&d) && has_conflict_markers(&String::from_utf8_lossy(&d)))
        })
        .cloned()
        .collect()
}

/// Human readable names of the two sides.
#[derive(Clone, Debug)]
pub struct SideLabels {
    pub ours: String,
    pub theirs: String,
    /// During a rebase "ours" is the target branch and "theirs" is your own work.
    pub swapped: bool,
}

/// A branch name pointing at `hash`, else the short hash.
fn name_of(repo: &Path, hash: &str) -> String {
    let points = format!("--points-at={hash}");
    read(repo, &["for-each-ref", &points, "--format=%(refname:short)", "refs/heads", "refs/remotes"])
        .run()
        .ok()
        .and_then(|o| o.text().lines().find(|l| !l.ends_with("/HEAD")).map(str::to_string))
        .unwrap_or_else(|| hash.chars().take(7).collect())
}

/// "abc1234 Subject".
fn describe(repo: &Path, rev: &str) -> String {
    read(repo, &["log", "-1", "--no-show-signature", "--format=%h %s", rev, "--"])
        .run()
        .map(|o| o.text().trim().to_string())
        .unwrap_or_else(|_| rev.chars().take(7).collect())
}

pub fn conflict_labels(repo: &Path) -> SideLabels {
    let current = current_branch(repo).unwrap_or_else(|| "HEAD".into());
    let dir = git_dir(repo).unwrap_or_default();
    let file = |name: &str| {
        std::fs::read_to_string(dir.join(name)).ok().map(|s| s.trim().to_string())
    };
    let labels = |ours: String, theirs: String| SideLabels { ours, theirs, swapped: false };
    match operation_in_progress(repo) {
        Some("rebase") => {
            let state = |n: &str| file(&format!("rebase-merge/{n}")).or_else(|| file(&format!("rebase-apply/{n}")));
            let onto = state("onto").map(|h| name_of(repo, &h)).unwrap_or_else(|| "upstream".into());
            let branch = state("head-name")
                .map(|n| n.strip_prefix("refs/heads/").unwrap_or(&n).to_string())
                .unwrap_or_else(|| "your branch".into());
            let commit = file("REBASE_HEAD").map(|h| describe(repo, &h)).unwrap_or_default();
            SideLabels {
                ours: format!("{onto} (rebase target)"),
                theirs: format!("{branch}: {commit}"),
                swapped: true,
            }
        }
        Some("merge") => {
            let theirs = file("MERGE_HEAD")
                .and_then(|h| h.lines().next().map(|h| name_of(repo, h)))
                .unwrap_or_else(|| "incoming".into());
            labels(current, theirs)
        }
        Some("cherry-pick") => {
            let commit = file("CHERRY_PICK_HEAD").map(|h| describe(repo, &h)).unwrap_or_default();
            labels(current, format!("picked commit {commit}"))
        }
        Some("revert") => {
            let commit = file("REVERT_HEAD").map(|h| describe(repo, &h)).unwrap_or_default();
            labels(current, format!("reverting {commit}"))
        }
        _ if dir.join("SQUASH_MSG").exists() => labels(current, "squashed changes".into()),
        // No operation: conflicts come from applying a stash.
        _ => labels(current, "stashed changes".into()),
    }
}

#[derive(Clone, Debug)]
pub struct OperationState {
    /// "merge" | "rebase" | "cherry-pick" | "revert"
    pub kind: &'static str,
    pub labels: SideLabels,
    /// Number of files still in conflict.
    pub unresolved: usize,
    /// Rebase progress: (current, total).
    pub step: Option<(u32, u32)>,
    /// Prepared commit message.
    pub message: Option<String>,
}

/// Everything a "merge in progress" banner needs. Cheap when nothing is going on.
pub fn operation_state(repo: &Path) -> Option<OperationState> {
    let kind = operation_in_progress(repo)?;
    let dir = git_dir(repo)?;
    let number = |name: &str| std::fs::read_to_string(dir.join(name)).ok()?.trim().parse().ok();
    let step = number("rebase-merge/msgnum")
        .zip(number("rebase-merge/end"))
        .or_else(|| number("rebase-apply/next").zip(number("rebase-apply/last")));
    Some(OperationState {
        kind,
        labels: conflict_labels(repo),
        unresolved: conflicted_paths(repo).map_or(0, |p| p.len()),
        step,
        message: pending_commit_message(repo),
    })
}
