//! Staging, unstaging and discarding single hunks or lines (`git apply`).
// Not all of it is wired into the UI yet.
#![allow(dead_code)]

use super::cmd::{read, write};
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineKind {
    Context,
    Added,
    Removed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiffLine {
    pub kind: LineKind,
    /// Without the +/-/space prefix and the '\n'. A CRLF file keeps its '\r'.
    pub text: String,
    pub old_line: Option<u32>,
    pub new_line: Option<u32>,
    /// The file ends here without a newline.
    pub no_eol: bool,
}

#[derive(Clone, Debug)]
pub struct Hunk {
    pub old_start: u32,
    pub old_count: u32,
    pub new_start: u32,
    pub new_count: u32,
    /// The "@@ ... @@ function" line.
    pub title: String,
    pub lines: Vec<DiffLine>,
}

#[derive(Clone, Debug)]
pub struct FilePatch {
    /// Everything before the first hunk.
    pub header: Vec<String>,
    pub hunks: Vec<Hunk>,
    /// Made from the index against HEAD (so it can only be unstaged).
    pub staged: bool,
}

#[derive(Clone, Debug)]
pub struct HunkSelection {
    pub hunk: usize,
    /// Indices into `Hunk::lines`; None = the whole hunk.
    pub lines: Option<Vec<usize>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PatchAction {
    /// Needs an unstaged patch.
    Stage,
    /// Needs a staged patch.
    Unstage,
    /// Throw the lines away from the work tree. Needs an unstaged patch.
    Discard,
}

/// The diff of one file split into hunks. Binary files have no hunks. Fails for
/// files that are not UTF-8, since their lines could not be written back.
pub fn file_patch(repo: &Path, change: &FileChange, staged: bool) -> GitResult<FilePatch> {
    file_patch_amend(repo, change, staged, false)
}

/// Like [`file_patch`], comparing staged changes against `HEAD`'s parent when `amend` is true.
pub fn file_patch_amend(
    repo: &Path,
    change: &FileChange,
    staged: bool,
    amend: bool,
) -> GitResult<FilePatch> {
    if change.kind == ChangeKind::Conflicted {
        return Err("Resolve the conflict first.".into());
    }
    let untracked = change.kind == ChangeKind::Untracked && !staged;
    let base = if staged && amend { amend_base(repo)? } else { None };
    let mut git = if untracked {
        read(repo, &["diff", "--no-index"])
    } else {
        read(repo, &["--literal-pathspecs", "diff"])
    };
    git = git.args(&DIFF_FLAGS).args(&["--no-textconv", "--unified=3"]);
    if staged {
        git = git.args(&["--cached"]);
    }
    if let Some(base) = &base {
        git = git.args(&[base]);
    }
    git = git.args(&["--"]);
    if untracked {
        git = git.args(&["/dev/null"]);
    } else if let Some(old) = &change.old_path {
        git = git.args(&[old]);
    }
    let out = git.args(&[&change.path]).output()?;
    if out.code != 0 && !(untracked && out.code == 1) {
        return Err(out.message());
    }
    let text = String::from_utf8(out.stdout)
        .map_err(|_| format!("{} is not UTF-8; stage the whole file.", change.path))?;
    Ok(parse_patch(&text, staged))
}

/// "-12,3" -> (12, 3); the count defaults to 1.
fn range(text: &str) -> Option<(u32, u32)> {
    let text = text.get(1..)?;
    match text.split_once(',') {
        Some((start, count)) => Some((start.parse().ok()?, count.parse().ok()?)),
        None => Some((text.parse().ok()?, 1)),
    }
}

fn parse_patch(text: &str, staged: bool) -> FilePatch {
    let mut patch = FilePatch { header: Vec::new(), hunks: Vec::new(), staged };
    let (mut old, mut new) = (0, 0);
    for line in text.split_terminator('\n') {
        if line.starts_with("@@ ") {
            let mut f = line.split(' ').skip(1);
            let (Some((old_start, old_count)), Some((new_start, new_count))) =
                (f.next().and_then(range), f.next().and_then(range))
            else {
                continue;
            };
            (old, new) = (old_start, new_start);
            patch.hunks.push(Hunk {
                old_start,
                old_count,
                new_start,
                new_count,
                title: line.to_string(),
                lines: Vec::new(),
            });
            continue;
        }
        let Some(hunk) = patch.hunks.last_mut() else {
            patch.header.push(line.to_string());
            continue;
        };
        let kind = match line.as_bytes().first() {
            Some(b' ') => LineKind::Context,
            Some(b'+') => LineKind::Added,
            Some(b'-') => LineKind::Removed,
            Some(b'\\') => {
                if let Some(last) = hunk.lines.last_mut() {
                    last.no_eol = true;
                }
                continue;
            }
            _ => continue,
        };
        let old_line = (kind != LineKind::Added).then_some(old);
        let new_line = (kind != LineKind::Removed).then_some(new);
        old += old_line.is_some() as u32;
        new += new_line.is_some() as u32;
        hunk.lines.push(DiffLine {
            kind,
            text: line[1..].to_string(),
            old_line,
            new_line,
            no_eol: false,
        });
    }
    patch
}

/// The lines of a hunk reduced to the selected changes. `reverse` means the
/// patch will be applied backwards, i.e. onto the "new" side.
fn reduce(hunk: &Hunk, selected: &dyn Fn(usize) -> bool, reverse: bool) -> Vec<(LineKind, String, bool)> {
    use LineKind::*;
    let mut lines = Vec::new();
    for (i, line) in hunk.lines.iter().enumerate() {
        let kind = match line.kind {
            Context => Context,
            kind if selected(i) => kind,
            // An unselected change: keep it if the target already has it.
            Added if reverse => Context,
            Removed if !reverse => Context,
            _ => continue,
        };
        lines.push((kind, line.text.clone(), line.no_eol));
    }

    // Only the last line of either side may lack its newline.
    let mut out = Vec::new();
    for i in 0..lines.len() {
        let (kind, text, no_eol) = lines[i].clone();
        if !no_eol {
            out.push((kind, text, false));
            continue;
        }
        let later_old = lines[i + 1..].iter().any(|l| l.0 != Added);
        let later_new = lines[i + 1..].iter().any(|l| l.0 != Removed);
        match kind {
            Removed => out.push((kind, text, !later_old)),
            Added => out.push((kind, text, !later_new)),
            Context if !later_old && !later_new => out.push((kind, text, true)),
            Context if later_old && later_new => out.push((kind, text, false)),
            // It ends one side but not the other: that is a change.
            Context => {
                out.push((Removed, text.clone(), !later_old));
                out.push((Added, text, !later_new));
            }
        }
    }
    out
}

/// The header for a patch that only partly creates, deletes or renames a file:
/// it has to become an ordinary modification of the current name.
fn modification_header(header: &[String], keep_new: bool, keep_deleted: bool) -> Vec<String> {
    let is_new = header.iter().any(|l| l.starts_with("new file mode"));
    let is_deleted = header.iter().any(|l| l.starts_with("deleted file mode"));
    let renamed = header.iter().any(|l| l.starts_with("rename ") || l.starts_with("copy "));
    if (is_new && keep_new) || (is_deleted && keep_deleted) {
        return header.to_vec();
    }
    // Take the name from whichever of ---/+++ is a real file.
    let new = header.iter().find_map(|l| l.strip_prefix("+++ ")).filter(|p| *p != "/dev/null");
    let old = header.iter().find_map(|l| l.strip_prefix("--- ")).filter(|p| *p != "/dev/null");
    let swap = |p: &str, from: &str, to: &str| {
        if let Some(quoted) = p.strip_prefix('"') {
            format!("\"{}", quoted.replacen(from, to, 1))
        } else {
            p.replacen(from, to, 1)
        }
    };
    let (a, b) = match (new, old) {
        (Some(new), _) => (swap(new, "b/", "a/"), new.to_string()),
        (None, Some(old)) => (old.to_string(), swap(old, "a/", "b/")),
        (None, None) => return header.to_vec(),
    };
    if !is_new && !is_deleted && !renamed {
        // Ordinary change: only leave out a mode change.
        return header
            .iter()
            .filter(|l| !l.starts_with("old mode") && !l.starts_with("new mode") && !l.starts_with("index "))
            .cloned()
            .collect();
    }
    vec![
        format!("diff --git {} {}", a.trim_end_matches('\t'), b.trim_end_matches('\t')),
        format!("--- {a}"),
        format!("+++ {b}"),
    ]
}

/// Text for `git apply`, or None if the selection contains no change.
fn build_patch(patch: &FilePatch, selection: &[HunkSelection], reverse: bool) -> Option<String> {
    let mut body = String::new();
    let mut delta: i64 = 0;
    let (mut old_empty, mut new_empty) = (true, true);
    for (index, hunk) in patch.hunks.iter().enumerate() {
        let picks: Vec<&HunkSelection> = selection.iter().filter(|s| s.hunk == index).collect();
        if picks.is_empty() {
            continue;
        }
        let selected = |i: usize| {
            picks.iter().any(|p| p.lines.as_ref().is_none_or(|l| l.contains(&i)))
        };
        let lines = reduce(hunk, &selected, reverse);
        if lines.iter().all(|l| l.0 == LineKind::Context) {
            continue;
        }
        let old_count = lines.iter().filter(|l| l.0 != LineKind::Added).count() as i64;
        let new_count = lines.iter().filter(|l| l.0 != LineKind::Removed).count() as i64;
        old_empty &= old_count == 0;
        new_empty &= new_count == 0;
        // The side the patch is matched against keeps its position, the other
        // one is shifted by what earlier hunks added. With a count of 0 the
        // start names the line *before*.
        let first = |start: u32, count: u32| start as i64 + (count == 0) as i64;
        let start = |first: i64, count: i64| first - (count == 0) as i64;
        let (old_first, new_first) = if reverse {
            let new_first = first(hunk.new_start, hunk.new_count);
            (new_first - delta, new_first)
        } else {
            let old_first = first(hunk.old_start, hunk.old_count);
            (old_first, old_first + delta)
        };
        delta += new_count - old_count;
        body.push_str(&format!(
            "@@ -{},{old_count} +{},{new_count} @@\n",
            start(old_first, old_count),
            start(new_first, new_count)
        ));
        for (kind, text, no_eol) in lines {
            body.push(match kind {
                LineKind::Context => ' ',
                LineKind::Added => '+',
                LineKind::Removed => '-',
            });
            body.push_str(&text);
            body.push('\n');
            if no_eol {
                body.push_str("\\ No newline at end of file\n");
            }
        }
    }
    if body.is_empty() {
        return None;
    }
    let mut text = modification_header(&patch.header, old_empty, new_empty).join("\n");
    text.push('\n');
    text.push_str(&body);
    Some(text)
}

/// Apply the selected hunks / lines of a [`file_patch`]. Fails without changing
/// anything if the file has changed since the patch was made.
pub fn apply_selection(
    repo: &Path,
    patch: &FilePatch,
    selection: &[HunkSelection],
    action: PatchAction,
) -> GitResult<()> {
    if patch.staged != (action == PatchAction::Unstage) {
        return Err("This action does not fit this diff.".into());
    }
    let reverse = action != PatchAction::Stage;
    let Some(text) = build_patch(patch, selection, reverse) else { return Ok(()) };
    let mut args = vec!["apply", "--whitespace=nowarn"];
    if action != PatchAction::Discard {
        args.push("--cached");
    }
    if reverse {
        args.push("--reverse");
    }
    args.push("-");
    write(repo, &args).input(text.into_bytes()).run()?;
    Ok(())
}

/// Hunks of any single-file unified diff ([`commit_diff`], [`compare_diff`],
/// [`stash_diff`]) for display.
pub fn parse_diff(text: &str) -> FilePatch {
    parse_patch(text, false)
}
