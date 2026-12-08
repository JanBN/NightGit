//! Pure model of a diff on screen: rows, changes, word differences, selection.
use crate::git::{FilePatch, HunkSelection, LineKind};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::ops::Range;

/// A line of the patch: (hunk, line).
pub type LineId = (usize, usize);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cell {
    /// None for unchanged lines outside of all hunks.
    pub id: Option<LineId>,
    pub kind: LineKind,
    pub old: Option<u32>,
    pub new: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Row {
    Hunk(usize),
    /// Hidden unchanged lines before hunk `index` (or after the last one).
    Gap { index: usize, count: u32 },
    Unified(Cell),
    Split(Option<Cell>, Option<Cell>),
}

impl Row {
    pub fn cells(&self) -> impl Iterator<Item = Cell> {
        let (a, b) = match *self {
            Row::Unified(c) => (Some(c), None),
            // A context line is the same on both sides.
            Row::Split(a, b) => (a, b.filter(|c| a.is_none_or(|a| a.id != c.id))),
            _ => (None, None),
        };
        a.into_iter().chain(b)
    }

    pub fn is_change(&self) -> bool {
        self.cells().any(|c| c.kind != LineKind::Context)
    }
}

fn patch_cell(patch: &FilePatch, hunk: usize, line: usize) -> Cell {
    let l = &patch.hunks[hunk].lines[line];
    Cell { id: Some((hunk, line)), kind: l.kind, old: l.old_line, new: l.new_line }
}

/// A context line, or a run of removed lines followed by added lines.
enum Block {
    Context(usize),
    Change(Vec<usize>, Vec<usize>),
}

fn blocks(patch: &FilePatch, hunk: usize) -> Vec<Block> {
    let lines = &patch.hunks[hunk].lines;
    let mut out = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        if lines[i].kind == LineKind::Context {
            out.push(Block::Context(i));
            i += 1;
            continue;
        }
        let (mut removed, mut added) = (Vec::new(), Vec::new());
        while i < lines.len() && lines[i].kind == LineKind::Removed {
            removed.push(i);
            i += 1;
        }
        while i < lines.len() && lines[i].kind == LineKind::Added {
            added.push(i);
            i += 1;
        }
        out.push(Block::Change(removed, added));
    }
    out
}

/// `new_len` is the number of lines of the new file (0 = unknown: no gaps).
pub fn build_rows(
    patch: &FilePatch,
    new_len: u32,
    split: bool,
    full: bool,
    expanded: &HashSet<usize>,
) -> Vec<Row> {
    let mut rows = Vec::new();
    // First new / old line not yet shown.
    let (mut next_new, mut next_old) = (1u32, 1u32);
    let gap = |rows: &mut Vec<Row>, index: usize, new: u32, old: u32, count: u32| {
        if count == 0 {
            return;
        }
        if !full && !expanded.contains(&index) {
            rows.push(Row::Gap { index, count });
            return;
        }
        for i in 0..count {
            let cell =
                Cell { id: None, kind: LineKind::Context, old: Some(old + i), new: Some(new + i) };
            rows.push(if split { Row::Split(Some(cell), Some(cell)) } else { Row::Unified(cell) });
        }
    };
    for (h, hunk) in patch.hunks.iter().enumerate() {
        // With a count of 0 the start names the line before.
        let first_new = hunk.new_start + (hunk.new_count == 0) as u32;
        let first_old = hunk.old_start + (hunk.old_count == 0) as u32;
        if new_len > 0 {
            gap(&mut rows, h, next_new, next_old, first_new.saturating_sub(next_new));
        }
        next_new = first_new + hunk.new_count;
        next_old = first_old + hunk.old_count;
        rows.push(Row::Hunk(h));
        if !split {
            rows.extend((0..hunk.lines.len()).map(|l| Row::Unified(patch_cell(patch, h, l))));
            continue;
        }
        for block in blocks(patch, h) {
            match block {
                Block::Context(l) => {
                    let cell = Some(patch_cell(patch, h, l));
                    rows.push(Row::Split(cell, cell));
                }
                Block::Change(removed, added) => {
                    for i in 0..removed.len().max(added.len()) {
                        let cell = |list: &[usize]| list.get(i).map(|&l| patch_cell(patch, h, l));
                        rows.push(Row::Split(cell(&removed), cell(&added)));
                    }
                }
            }
        }
    }
    if new_len > 0 && !patch.hunks.is_empty() {
        let count = (new_len + 1).saturating_sub(next_new);
        gap(&mut rows, patch.hunks.len(), next_new, next_old, count);
    }
    rows
}

/// Index of the first row of every run of changed rows.
pub fn changes(rows: &[Row]) -> Vec<usize> {
    let mut out = Vec::new();
    let mut inside = false;
    for (i, row) in rows.iter().enumerate() {
        let change = row.is_change();
        if change && !inside {
            out.push(i);
        }
        inside = change;
    }
    out
}

/// The next change in the given direction, wrapping around.
pub fn step_change(count: usize, current: Option<usize>, forward: bool) -> Option<usize> {
    if count == 0 {
        return None;
    }
    Some(match current {
        None if forward => 0,
        None => count - 1,
        Some(i) => (i.min(count - 1) + if forward { 1 } else { count - 1 }) % count,
    })
}

/// The selected changed lines in the form `apply_selection` expects.
pub fn hunk_selection(patch: &FilePatch, selected: &BTreeSet<LineId>) -> Vec<HunkSelection> {
    let mut out: Vec<HunkSelection> = Vec::new();
    for &(h, l) in selected {
        let changed = patch
            .hunks
            .get(h)
            .and_then(|hunk| hunk.lines.get(l))
            .is_some_and(|line| line.kind != LineKind::Context);
        if !changed {
            continue;
        }
        match out.last_mut() {
            Some(s) if s.hunk == h => s.lines.get_or_insert_default().push(l),
            _ => out.push(HunkSelection { hunk: h, lines: Some(vec![l]) }),
        }
    }
    out
}

#[derive(PartialEq, Clone, Copy)]
enum Class {
    Word,
    Space,
    Other,
}

fn tokens(s: &str) -> Vec<Range<usize>> {
    let mut out: Vec<Range<usize>> = Vec::new();
    let mut last = Class::Other;
    for (i, c) in s.char_indices() {
        let class = if c.is_alphanumeric() || c == '_' {
            Class::Word
        } else if c.is_whitespace() {
            Class::Space
        } else {
            Class::Other
        };
        match out.last_mut() {
            Some(r) if class == last && class != Class::Other => r.end = i + c.len_utf8(),
            _ => out.push(i..i + c.len_utf8()),
        }
        last = class;
    }
    out
}

/// Byte ranges that differ between two versions of a line. Empty when the lines
/// have too little in common for the marks to help.
pub fn word_diff(old: &str, new: &str) -> (Vec<Range<usize>>, Vec<Range<usize>>) {
    let (a, b) = (tokens(old), tokens(new));
    let same = |i: usize, j: usize| old[a[i].clone()] == new[b[j].clone()];
    let mut start = 0;
    while start < a.len() && start < b.len() && same(start, start) {
        start += 1;
    }
    let mut end = 0;
    while end < a.len() - start
        && end < b.len() - start
        && same(a.len() - 1 - end, b.len() - 1 - end)
    {
        end += 1;
    }
    let (n, m) = (a.len() - start - end, b.len() - start - end);
    let (mut keep_a, mut keep_b) = (vec![false; a.len()], vec![false; b.len()]);
    for i in (0..start).chain(a.len() - end..a.len()) {
        keep_a[i] = true;
    }
    for j in (0..start).chain(b.len() - end..b.len()) {
        keep_b[j] = true;
    }
    // Longest common subsequence of the middle part, if it is reasonably small.
    if n > 0 && m > 0 && n * m <= 160_000 {
        let w = m + 1;
        let mut table = vec![0u32; (n + 1) * w];
        for i in (0..n).rev() {
            for j in (0..m).rev() {
                table[i * w + j] = if same(start + i, start + j) {
                    table[(i + 1) * w + j + 1] + 1
                } else {
                    table[(i + 1) * w + j].max(table[i * w + j + 1])
                };
            }
        }
        let (mut i, mut j) = (0, 0);
        while i < n && j < m {
            if same(start + i, start + j) {
                (keep_a[start + i], keep_b[start + j]) = (true, true);
                i += 1;
                j += 1;
            } else if table[(i + 1) * w + j] >= table[i * w + j + 1] {
                i += 1;
            } else {
                j += 1;
            }
        }
    }
    let common: usize = a
        .iter()
        .zip(&keep_a)
        .filter(|(r, keep)| **keep && !old[(*r).clone()].trim().is_empty())
        .map(|(r, _)| r.len())
        .sum();
    let longest = old.trim().len().max(new.trim().len());
    if common * 10 < longest * 3 {
        return (Vec::new(), Vec::new());
    }
    let ranges = |tokens: &[Range<usize>], keep: &[bool]| {
        let mut out: Vec<Range<usize>> = Vec::new();
        for (r, _) in tokens.iter().zip(keep).filter(|(_, k)| !**k) {
            match out.last_mut() {
                Some(last) if last.end == r.start => last.end = r.end,
                _ => out.push(r.clone()),
            }
        }
        out
    };
    (ranges(&a, &keep_a), ranges(&b, &keep_b))
}

/// Word marks for all paired lines of a patch.
pub fn word_marks(patch: &FilePatch) -> HashMap<LineId, Vec<Range<usize>>> {
    const MAX_PAIRS: usize = 4_000;
    const MAX_LINE: usize = 2_000;
    let mut out = HashMap::new();
    let mut pairs = 0;
    for (h, hunk) in patch.hunks.iter().enumerate() {
        for block in blocks(patch, h) {
            let Block::Change(removed, added) = block else { continue };
            for (&r, &a) in removed.iter().zip(&added) {
                let old = hunk.lines[r].text.trim_end_matches('\r');
                let new = hunk.lines[a].text.trim_end_matches('\r');
                if pairs >= MAX_PAIRS || old.len() > MAX_LINE || new.len() > MAX_LINE {
                    continue;
                }
                pairs += 1;
                let (x, y) = word_diff(old, new);
                out.insert((h, r), x);
                out.insert((h, a), y);
            }
        }
    }
    out
}
