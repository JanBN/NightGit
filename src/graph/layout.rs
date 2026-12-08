//! Lane assignment. Computed once per data set, O(commits * lanes).
//!
//! Output is stored per row: one node, plus the line segments of the "gap" that
//! runs from the center of that row to the center of the next one. Painting a
//! range of rows therefore only touches the data of that range.
use std::collections::HashMap;

use crate::model::Commit;
use crate::theme::LANES;

/// Color index of the line leading to "Uncommitted Changes".
pub const GREY: u8 = u8::MAX;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Node {
    pub lane: u16,
    pub color: u8,
}

/// A line from lane `from` (center of row r) to lane `to` (center of row r + 1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Seg {
    pub from: u16,
    pub to: u16,
    pub color: u8,
}

#[derive(Default)]
pub struct Layout {
    /// One per display row (the uncommitted row, if any, is row 0).
    pub nodes: Vec<Node>,
    /// `segs[seg_start[r]..seg_start[r + 1]]` belong to row r. Length = rows + 1.
    seg_start: Vec<usize>,
    segs: Vec<Seg>,
    /// Number of lanes the widest row needs.
    pub lanes: usize,
    /// Some parent is not part of the loaded commits.
    pub truncated: bool,
}

impl Layout {
    pub fn segments(&self, row: usize) -> &[Seg] {
        &self.segs[self.seg_start[row]..self.seg_start[row + 1]]
    }
}

#[derive(Clone, Copy)]
struct Lane {
    /// Commit index this line is heading to; ids >= commits.len() are outside the window.
    target: usize,
    color: u8,
}

fn free_slot(lanes: &mut Vec<Option<Lane>>) -> usize {
    lanes.iter().position(Option::is_none).unwrap_or_else(|| {
        lanes.push(None);
        lanes.len() - 1
    })
}

/// Lowest color no active lane is using, so colors are reused once a branch ends.
/// With every color taken, rotate.
fn next_color(lanes: &[Option<Lane>], rotation: &mut usize) -> u8 {
    let used = lanes
        .iter()
        .flatten()
        .filter(|l| l.color != GREY)
        .fold(0u32, |m, l| m | 1 << l.color);
    let pick = (0..LANES.len()).find(|c| used & (1 << c) == 0).unwrap_or_else(|| {
        *rotation += 1;
        *rotation % LANES.len()
    });
    pick as u8
}

fn idx(lane: usize) -> u16 {
    lane.min(u16::MAX as usize) as u16
}

/// `commits` are newest first (children before parents). With `uncommitted`, an extra
/// row 0 is produced and connected to `head` (index into `commits`) if it is loaded.
pub fn compute(commits: &[Commit], head: Option<usize>, uncommitted: bool) -> Layout {
    let n = commits.len();
    let rows = n + usize::from(uncommitted);
    let mut out = Layout {
        nodes: Vec::with_capacity(rows),
        seg_start: Vec::with_capacity(rows + 1),
        segs: Vec::with_capacity(rows * 3),
        ..Default::default()
    };
    out.seg_start.push(0);

    let mut ids: HashMap<&str, usize> = HashMap::with_capacity(n);
    for (i, c) in commits.iter().enumerate() {
        ids.insert(c.hash.as_str(), i);
    }
    let mut missing = n;

    let mut lanes: Vec<Option<Lane>> = Vec::new();
    // Lines leaving the previous row: (start lane, lane they travel in).
    let mut links: Vec<(usize, usize)> = Vec::new();
    let mut rotation = 0;

    if uncommitted {
        out.nodes.push(Node { lane: 0, color: GREY });
        out.lanes = 1;
        if let Some(h) = head {
            lanes.push(Some(Lane { target: h, color: GREY }));
            links.push((0, 0));
        }
    }

    for (i, commit) in commits.iter().enumerate() {
        // Leftmost line arriving here decides the lane; the first colored one the color.
        let mut node = None;
        let mut color = None;
        for (l, lane) in lanes.iter().enumerate() {
            if let Some(lane) = lane.filter(|lane| lane.target == i) {
                node.get_or_insert(l);
                if lane.color != GREY {
                    color = Some(lane.color);
                    break;
                }
            }
        }
        let color = color.unwrap_or_else(|| next_color(&lanes, &mut rotation));
        let node = node.unwrap_or_else(|| free_slot(&mut lanes));

        // Close the gap above this row, now that the node position is known.
        if !out.nodes.is_empty() {
            for &(from, via) in &links {
                // A branch tip placed in an empty slot has no lane yet and no link to it.
                let Some(lane) = lanes[via] else { continue };
                let to = if lane.target == i { node } else { via };
                out.segs.push(Seg { from: idx(from), to: idx(to), color: lane.color });
            }
            out.seg_start.push(out.segs.len());
        }
        links.clear();
        out.nodes.push(Node { lane: idx(node), color });

        for lane in lanes.iter_mut() {
            if lane.is_some_and(|l| l.target == i) {
                *lane = None;
            }
        }
        out.lanes = out.lanes.max(node + 1);
        // Lines that merely pass by.
        links.extend((0..lanes.len()).filter(|&l| lanes[l].is_some()).map(|l| (l, l)));

        for (k, parent) in commit.parents.iter().enumerate() {
            let target = *ids.entry(parent.as_str()).or_insert_with(|| {
                missing += 1;
                missing - 1
            });
            out.truncated |= target >= n;
            if k == 0 {
                // The first parent always continues straight down.
                lanes[node] = Some(Lane { target, color });
                links.push((node, node));
            } else if let Some(l) = lanes.iter().position(|l| l.is_some_and(|l| l.target == target)) {
                if l != node {
                    links.push((node, l));
                }
            } else {
                let c = next_color(&lanes, &mut rotation);
                let l = free_slot(&mut lanes);
                lanes[l] = Some(Lane { target, color: c });
                links.push((node, l));
            }
        }
        while lanes.last().is_some_and(Option::is_none) {
            lanes.pop();
        }
        out.lanes = out.lanes.max(lanes.len());
    }

    // Whatever is still open runs off the bottom.
    if !out.nodes.is_empty() {
        for &(from, via) in &links {
            let Some(lane) = lanes[via] else { continue };
            out.segs.push(Seg { from: idx(from), to: idx(via), color: lane.color });
        }
        out.seg_start.push(out.segs.len());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn commit(hash: &str, parents: &[&str]) -> Commit {
        Commit {
            hash: hash.into(),
            parents: parents.iter().map(|p| p.to_string()).collect(),
            author: String::new(),
            email: String::new(),
            timestamp: 0,
            date: String::new(),
            refs: Vec::new(),
            subject: String::new(),
        }
    }

    fn lanes_of(l: &Layout) -> Vec<u16> {
        l.nodes.iter().map(|n| n.lane).collect()
    }

    fn edges(l: &Layout, row: usize) -> Vec<(u16, u16)> {
        let mut e: Vec<_> = l.segments(row).iter().map(|s| (s.from, s.to)).collect();
        e.sort();
        e
    }

    #[test]
    fn empty() {
        let l = compute(&[], None, false);
        assert!(l.nodes.is_empty() && !l.truncated);
        let l = compute(&[], None, true);
        assert_eq!(l.nodes.len(), 1);
        assert!(l.segments(0).is_empty());
    }

    #[test]
    fn linear() {
        let c = [commit("c", &["b"]), commit("b", &["a"]), commit("a", &[])];
        let l = compute(&c, Some(0), false);
        assert_eq!(lanes_of(&l), [0, 0, 0]);
        assert_eq!(l.lanes, 1);
        assert!(!l.truncated);
        assert_eq!(edges(&l, 0), [(0, 0)]);
        assert_eq!(edges(&l, 1), [(0, 0)]);
        assert!(edges(&l, 2).is_empty());
        assert!(l.nodes.iter().all(|n| n.color == l.nodes[0].color));
    }

    #[test]
    fn branch_and_merge() {
        let c = [
            commit("m", &["a", "b"]),
            commit("a", &["r"]),
            commit("b", &["r"]),
            commit("r", &[]),
        ];
        let l = compute(&c, Some(0), false);
        assert_eq!(lanes_of(&l), [0, 0, 1, 0]);
        assert_eq!(edges(&l, 0), [(0, 0), (0, 1)]);
        assert_eq!(edges(&l, 1), [(0, 0), (1, 1)]);
        // Both lines converge on the root.
        assert_eq!(edges(&l, 2), [(0, 0), (1, 0)]);
        assert_ne!(l.nodes[0].color, l.nodes[2].color);
        assert_eq!(l.nodes[3].color, l.nodes[0].color);
    }

    #[test]
    fn merge_into_existing_lane() {
        // t is a tip on "b"; m later merges "b" as well.
        let c = [
            commit("t", &["b"]),
            commit("m", &["a", "b"]),
            commit("b", &["a"]),
            commit("a", &[]),
        ];
        let l = compute(&c, None, false);
        assert_eq!(lanes_of(&l), [0, 1, 0, 0]);
        assert_eq!(l.lanes, 2);
        // Line from t passes, m continues down and also joins that line (curving to b).
        assert_eq!(edges(&l, 1), [(0, 0), (1, 0), (1, 1)]);
    }

    #[test]
    fn octopus() {
        let c = [
            commit("m", &["a", "b", "c"]),
            commit("c", &["r"]),
            commit("b", &["r"]),
            commit("a", &["r"]),
            commit("r", &[]),
        ];
        let l = compute(&c, None, false);
        assert_eq!(lanes_of(&l), [0, 2, 1, 0, 0]);
        assert_eq!(l.lanes, 3);
        assert_eq!(edges(&l, 0), [(0, 0), (0, 1), (0, 2)]);
        assert_eq!(edges(&l, 3), [(0, 0), (1, 0), (2, 0)]);
    }

    #[test]
    fn colors_are_reused_after_a_branch_ends() {
        let c = [
            commit("m", &["a", "s"]),
            commit("s", &["a"]),
            commit("a", &["n"]),
            commit("n", &["b", "t"]),
            commit("t", &["b"]),
            commit("b", &[]),
        ];
        let l = compute(&c, None, false);
        assert_ne!(l.nodes[1].color, l.nodes[0].color);
        assert_eq!(l.nodes[4].color, l.nodes[1].color);
    }

    #[test]
    fn multiple_roots_reuse_lanes() {
        let c = [commit("b", &["a"]), commit("a", &[]), commit("y", &["x"]), commit("x", &[])];
        let l = compute(&c, None, false);
        assert_eq!(lanes_of(&l), [0, 0, 0, 0]);
        assert!(edges(&l, 1).is_empty());
        assert_eq!(edges(&l, 2), [(0, 0)]);
    }

    #[test]
    fn missing_parents_run_to_bottom() {
        let c = [commit("m", &["gone1", "gone2"]), commit("t", &["gone1"]), commit("u", &[])];
        let l = compute(&c, None, false);
        assert!(l.truncated);
        assert_eq!(lanes_of(&l), [0, 2, 3]);
        for row in 0..3 {
            assert!(edges(&l, row).iter().any(|e| e.1 == 0));
            assert!(edges(&l, row).iter().any(|e| e.1 == 1));
        }
        assert!(edges(&l, 2).contains(&(2, 2)));
    }

    #[test]
    fn uncommitted_connects_to_head() {
        // "n" is newer than HEAD "h" and must not sit on the grey line.
        let c = [commit("n", &["h"]), commit("h", &["a"]), commit("a", &[])];
        let l = compute(&c, Some(1), true);
        assert_eq!(lanes_of(&l), [0, 1, 0, 0]);
        assert_eq!(l.nodes[0].color, GREY);
        assert_eq!(l.segments(0), [Seg { from: 0, to: 0, color: GREY }]);
        assert_eq!(edges(&l, 1), [(0, 0), (1, 0)]);
        assert!(l.segments(1).iter().any(|s| s.color == GREY));
        // HEAD takes the color of the real branch, not grey.
        assert_eq!(l.nodes[2].color, l.nodes[1].color);
    }

    #[test]
    fn uncommitted_without_loaded_head() {
        let c = [commit("b", &["a"]), commit("a", &[])];
        let l = compute(&c, None, true);
        assert_eq!(l.nodes.len(), 3);
        assert!(l.segments(0).is_empty());
        assert_eq!(lanes_of(&l), [0, 0, 0]);
    }

    #[test]
    fn large_history() {
        // 100k commits: a mainline with a side branch merged every 10 commits.
        let c: Vec<Commit> = (0..100_000usize)
            .map(|i| {
                let mut c = commit(&i.to_string(), &[]);
                c.parents.push((i + 1).to_string());
                if i % 10 == 0 {
                    c.parents.push((i + 5).to_string());
                }
                c
            })
            .collect();
        let l = compute(&c, Some(0), true);
        assert_eq!(l.nodes.len(), 100_001);
        assert!(l.lanes <= 3);
        assert_eq!(l.seg_start.len(), l.nodes.len() + 1);
    }
}
