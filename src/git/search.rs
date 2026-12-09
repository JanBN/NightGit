//! Text search in the files of a repository (`git grep`).
use super::cmd::read;
use super::*;
use std::collections::HashMap;
use std::ops::Range;

/// Lines kept per file and in total; the rest is only reported as truncated.
const PER_FILE: usize = 200;
const TOTAL_LINES: usize = 10_000;
/// Longer lines are cut (minified files).
const MAX_LINE_CHARS: usize = 1000;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SearchQuery {
    pub pattern: String,
    pub case_sensitive: bool,
    pub whole_word: bool,
    pub regex: bool,
    /// Comma separated globs, like VS Code's "files to include".
    pub include: String,
    pub exclude: String,
}

#[derive(Clone, Debug)]
pub struct SearchLine {
    /// 1-based.
    pub line: usize,
    pub text: String,
    /// Byte ranges of the matches in `text`.
    pub ranges: Vec<Range<usize>>,
}

#[derive(Clone, Debug)]
pub struct SearchFile {
    pub path: String,
    pub lines: Vec<SearchLine>,
    pub matches: usize,
}

#[derive(Clone, Debug, Default)]
pub struct SearchResults {
    pub files: Vec<SearchFile>,
    pub matches: usize,
    pub truncated: bool,
}

/// `*.cs, src/**` -> git pathspecs. A name without a slash matches at any depth,
/// a name without wildcards also matches everything below it.
fn pathspecs(list: &str, exclude: bool) -> Vec<String> {
    let magic = if exclude { ":(exclude,glob)" } else { ":(glob)" };
    let mut out = Vec::new();
    for raw in list.split(',') {
        let folder = raw.trim().ends_with('/');
        let p = raw.trim().trim_start_matches("./").trim_matches('/');
        if p.is_empty() {
            continue;
        }
        let base = if p.contains('/') { p.to_string() } else { format!("**/{p}") };
        if folder || !p.contains(['*', '?', '[']) {
            out.push(format!("{magic}{base}/**"));
        }
        out.push(format!("{magic}{base}"));
    }
    out
}

struct Record {
    path: String,
    line: usize,
    column: usize,
    text: Vec<u8>,
}

/// `path NUL line NUL column NUL text` per line.
fn parse(out: &[u8]) -> Vec<Record> {
    out.split(|&b| b == b'\n')
        .filter_map(|row| {
            let mut f = row.splitn(4, |&b| b == 0);
            let path = String::from_utf8_lossy(f.next()?).into_owned();
            let line = std::str::from_utf8(f.next()?).ok()?.trim().parse().ok()?;
            let column = std::str::from_utf8(f.next()?).ok()?.trim().parse().ok()?;
            let text = f.next()?;
            let text = text.strip_suffix(b"\r").unwrap_or(text).to_vec();
            Some(Record { path, line, column, text })
        })
        .collect()
}

fn grep(repo: &Path, query: &SearchQuery, only_matching: bool, perl: bool) -> GitResult<Vec<Record>> {
    let max = PER_FILE.to_string();
    let mut args: Vec<&str> = vec![
        "grep",
        "-n",
        "--column",
        "-z",
        "-I",
        "--no-color",
        "--untracked",
        "--exclude-standard",
        "-m",
        &max,
        if query.regex { if perl { "-P" } else { "-E" } } else { "-F" },
    ];
    if !query.case_sensitive {
        args.push("-i");
    }
    if query.whole_word {
        args.push("-w");
    }
    if only_matching {
        args.push("-o");
    }
    args.extend(["-e", query.pattern.as_str(), "--"]);
    let specs: Vec<String> =
        pathspecs(&query.include, false).into_iter().chain(pathspecs(&query.exclude, true)).collect();
    let out = read(repo, &args).args(&specs).output()?;
    match out.code {
        0 => Ok(parse(&out.stdout)),
        1 => Ok(Vec::new()),
        _ => {
            let message = out.message();
            if perl && message.to_lowercase().contains("perl") {
                return grep(repo, query, only_matching, false);
            }
            Err(message.trim().to_string())
        }
    }
}

/// Search the working tree (tracked and untracked files, minus ignored ones).
pub fn search_content(repo: &Path, query: &SearchQuery) -> GitResult<SearchResults> {
    if query.pattern.is_empty() {
        return Ok(SearchResults::default());
    }
    // For a regex only git knows what matched; its column is right for the first
    // match of a line only, so the others are located by their text.
    let (lines, matches) = std::thread::scope(|s| {
        let m = query.regex.then(|| s.spawn(|| grep(repo, query, true, true)));
        let l = grep(repo, query, false, true);
        (l, m.map(|m| m.join().unwrap_or_else(|_| Err("search failed".into()))))
    });
    let lines = lines?;
    let mut matched: HashMap<(String, usize), Vec<(usize, Vec<u8>)>> = HashMap::new();
    for r in matches.and_then(Result::ok).unwrap_or_default() {
        matched.entry((r.path, r.line)).or_default().push((r.column.saturating_sub(1), r.text));
    }

    let mut results = SearchResults::default();
    let mut kept = 0;
    for r in lines {
        let mut text = String::from_utf8_lossy(&r.text).into_owned();
        let found = if query.regex {
            let parts = matched.remove(&(r.path.clone(), r.line)).unwrap_or_default();
            locate(&text, &parts)
        } else {
            literal_ranges(&text, &query.pattern, query.case_sensitive, query.whole_word)
        };
        let count = found.len().max(1);
        results.matches += count;
        if kept >= TOTAL_LINES {
            results.truncated = true;
            continue;
        }
        kept += 1;
        if let Some((cut, _)) = text.char_indices().nth(MAX_LINE_CHARS) {
            text.truncate(cut);
        }
        let ranges: Vec<_> = found.into_iter().filter(|m| m.end <= text.len()).collect();
        let line = SearchLine { line: r.line, text, ranges };
        match results.files.last_mut() {
            Some(file) if file.path == r.path => {
                file.matches += count;
                file.lines.push(line);
            }
            _ => results.files.push(SearchFile { path: r.path, matches: count, lines: vec![line] }),
        }
    }
    results.files.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(results)
}

/// Positions of git's `-o` matches (column of the first one, then text only).
fn locate(text: &str, parts: &[(usize, Vec<u8>)]) -> Vec<Range<usize>> {
    let mut out: Vec<Range<usize>> = Vec::new();
    for (i, (column, found)) in parts.iter().enumerate() {
        let found = String::from_utf8_lossy(found);
        let from = out.last().map_or(0, |r| r.end);
        let start = if i == 0 && text.get(*column..).is_some_and(|t| t.starts_with(found.as_ref())) {
            Some(*column)
        } else {
            text.get(from..).and_then(|t| t.find(found.as_ref())).map(|p| p + from)
        };
        if let Some(start) = start.filter(|_| !found.is_empty()) {
            out.push(start..start + found.len());
        }
    }
    out
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Where `pattern` occurs in `text`, like `git grep -F` with `-i` / `-w`.
fn literal_ranges(text: &str, pattern: &str, case_sensitive: bool, whole_word: bool) -> Vec<Range<usize>> {
    let fold = |c: char| -> Vec<char> {
        if case_sensitive { vec![c] } else { c.to_lowercase().collect() }
    };
    let want: Vec<char> = pattern.chars().flat_map(fold).collect();
    let mut out: Vec<Range<usize>> = Vec::new();
    if want.is_empty() {
        return out;
    }
    let mut from = 0;
    for (start, _) in text.char_indices() {
        if start < from {
            continue;
        }
        let mut k = 0;
        let mut end = None;
        for (i, c) in text[start..].char_indices() {
            let folded = fold(c);
            if want[k..].len() < folded.len() || want[k..k + folded.len()] != folded[..] {
                break;
            }
            k += folded.len();
            if k == want.len() {
                end = Some(start + i + c.len_utf8());
                break;
            }
        }
        let Some(end) = end else { continue };
        if whole_word
            && (text[..start].chars().next_back().is_some_and(is_word)
                || text[end..].chars().next().is_some_and(is_word))
        {
            continue;
        }
        out.push(start..end);
        from = end;
    }
    out
}
