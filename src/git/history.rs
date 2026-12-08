//! History of one file and blame.
// Not all of it is wired into the UI yet.
#![allow(dead_code)]

use super::cmd::read;
use super::*;
use std::collections::HashMap;

#[derive(Clone, Debug)]
pub struct FileRevision {
    pub commit: Commit,
    /// The file's name in that commit (`old_path` set where it was renamed).
    pub change: FileChange,
}

/// Commits that touched `path`, following renames, newest first. Use
/// [`commit_diff`] with `commit.hash` and `change.path` for the diff.
pub fn file_history(repo: &Path, path: &str, max_count: usize) -> GitResult<Vec<FileRevision>> {
    let max = format!("--max-count={max_count}");
    // 0x01 marks the start of each commit.
    let format = format!("--format=%x01{}", &parse::LOG_FORMAT["--format=".len()..]);
    let out = read(repo, &["--literal-pathspecs", "log", "-z", "--follow", "--name-status"])
        .args(&["--find-renames", "--decorate=full", "--no-show-signature", "--encoding=UTF-8"])
        .args(&[DATE_FORMAT, &format, &max, "--", path])
        .output()?;
    if out.code != 0 {
        let message = out.message();
        if message.contains("does not have any commits") {
            return Ok(Vec::new());
        }
        return Err(message);
    }
    Ok(out
        .text()
        .split('\u{1}')
        .filter_map(|record| {
            // Eight format fields, then the name-status entries.
            let end = record.match_indices('\0').nth(7)?.0 + 1;
            let commit = parse::log(&record[..end], true).pop()?;
            let change = parse::name_status(&record[end..]).pop()?;
            Some(FileRevision { commit, change })
        })
        .collect())
}

#[derive(Clone, Debug)]
pub struct BlameLine {
    /// All zeros for a line that is not committed yet.
    pub hash: String,
    pub author: String,
    pub timestamp: i64,
    /// Empty for uncommitted lines.
    pub date: String,
    pub subject: String,
    /// 1-based line number now.
    pub line: u32,
    /// Line number in that commit.
    pub original_line: u32,
    pub text: String,
}

/// Who last changed each line; `rev` None = the work tree file.
pub fn blame(repo: &Path, path: &str, rev: Option<&str>) -> GitResult<Vec<BlameLine>> {
    let mut git = read(repo, &["blame", "--porcelain", "--encoding=UTF-8"]);
    if let Some(rev) = rev {
        check_name(rev)?;
        git = git.args(&[rev]);
    }
    let out = git.args(&["--", path]).run()?;

    // (author, time, summary) is printed only the first time a commit appears.
    let mut commits: HashMap<String, (String, i64, String)> = HashMap::new();
    let mut lines = Vec::new();
    let (mut hash, mut original_line, mut line) = (String::new(), 0, 0);
    let text = out.text();
    for row in text.split_terminator('\n') {
        if let Some(content) = row.strip_prefix('\t') {
            let (author, timestamp, subject) = commits.get(&hash).cloned().unwrap_or_default();
            lines.push(BlameLine {
                hash: hash.clone(),
                author,
                timestamp,
                date: String::new(),
                subject,
                line,
                original_line,
                text: content.trim_end_matches('\r').to_string(),
            });
            continue;
        }
        let (key, value) = row.split_once(' ').unwrap_or((row, ""));
        if key.len() >= 40 && key.bytes().all(|b| b.is_ascii_hexdigit()) {
            hash = key.to_string();
            let mut numbers = value.split(' ').map(|n| n.parse().unwrap_or(0));
            original_line = numbers.next().unwrap_or(0);
            line = numbers.next().unwrap_or(0);
            continue;
        }
        let entry = commits.entry(hash.clone()).or_default();
        match key {
            "author" => entry.0 = value.to_string(),
            "author-time" => entry.1 = value.parse().unwrap_or(0),
            "summary" => entry.2 = value.to_string(),
            _ => {}
        }
    }
    add_dates(repo, &mut lines)?;
    Ok(lines)
}

/// Porcelain blame has no formatted date; ask git once for all commits.
fn add_dates(repo: &Path, lines: &mut [BlameLine]) -> GitResult<()> {
    let mut hashes: Vec<&str> = lines
        .iter()
        .map(|l| l.hash.as_str())
        .filter(|h| h.bytes().any(|b| b != b'0'))
        .collect();
    hashes.sort();
    hashes.dedup();
    if hashes.is_empty() {
        return Ok(());
    }
    let input = hashes.join("\n") + "\n";
    let out = read(repo, &["log", "--no-walk=unsorted", "--stdin", "--no-show-signature"])
        .args(&[DATE_FORMAT, "--format=%H%x09%ad"])
        .input(input.into_bytes())
        .run()?;
    let text = out.text();
    let dates: HashMap<&str, &str> = text.lines().filter_map(|l| l.split_once('\t')).collect();
    for line in lines {
        if let Some(date) = dates.get(line.hash.as_str()) {
            line.date = date.trim_start_matches('0').to_string();
        }
    }
    Ok(())
}

#[derive(Clone, Debug)]
pub struct ReflogEntry {
    /// e.g. "HEAD@{2}".
    pub selector: String,
    /// Where the ref pointed after this entry.
    pub hash: String,
    /// "commit", "checkout", "reset", "rebase (finish)", ...
    pub action: String,
    pub message: String,
    /// When it happened.
    pub date: String,
    /// Subject of the commit at `hash`.
    pub subject: String,
}

/// Where `reference` ("HEAD" or a branch) has been, newest first. Go back with
/// [`reset`] / [`reset_keep`], or keep both with [`create_branch_only`].
pub fn reflog(repo: &Path, reference: &str, max_count: usize) -> GitResult<Vec<ReflogEntry>> {
    check_name(reference)?;
    let max = format!("--max-count={max_count}");
    // With --date the %gd selector carries the time of the entry itself.
    let out = read(repo, &["log", "--walk-reflogs", "-z", "--no-show-signature", "--encoding=UTF-8"])
        .args(&[DATE_FORMAT, "--format=%H%x00%gd%x00%gs%x00%s", &max, reference, "--"])
        .output()?;
    if out.code != 0 {
        let message = out.message();
        if message.contains("does not have any commits") || message.contains("bad revision") {
            return Ok(Vec::new());
        }
        return Err(message);
    }
    let text = out.text();
    let fields: Vec<&str> = text.split('\0').collect();
    Ok(fields
        .chunks_exact(4)
        .enumerate()
        .map(|(i, f)| {
            let date = f[1]
                .split_once("@{")
                .map_or("", |(_, d)| d.trim_end_matches('}').trim_start_matches('0'));
            let (action, message) = f[2].split_once(": ").unwrap_or((f[2], ""));
            ReflogEntry {
                selector: format!("{reference}@{{{i}}}"),
                hash: f[0].to_string(),
                action: action.to_string(),
                message: message.to_string(),
                date: date.to_string(),
                subject: f[3].to_string(),
            }
        })
        .collect())
}

/// Move the branch to `hash` but keep uncommitted changes; refuses (changing
/// nothing) if they are in the way.
pub fn reset_keep(repo: &Path, hash: &str) -> GitResult<String> {
    check_name(hash)?;
    Ok(super::cmd::write(repo, &["reset", "--keep", hash, "--"]).run()?.message())
}

/// All tracked and non-ignored untracked files in the repository, sorted by path.
pub fn repo_files(repo: &Path) -> GitResult<Vec<String>> {
    let out = read(
        repo,
        &["--literal-pathspecs", "ls-files", "-z", "--cached", "--others", "--exclude-standard"],
    )
    .run()?;
    let mut files: Vec<String> = out
        .text()
        .split('\0')
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect();
    files.sort_by(|a, b| a.to_lowercase().cmp(&b.to_lowercase()).then_with(|| a.cmp(b)));
    files.dedup();
    Ok(files)
}
