//! Tests of the pure view logic and headless runs of the views against
//! throw-away repositories (below the temporary folder).
use super::common::Task;
use super::conflicts::{MergeRow, apply_in_text, editor_text, file_text, result_line, sides};
use super::diffdoc::{self, Row};
use super::rebase::{Item, Kind, move_item, problem, rewritten, steps};
use super::*;
use crate::git::{self, LineKind, RebaseAction, RebaseCommit, Resolution};
use crate::model::{ChangeKind, FileChange};
use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

// ------------------------------------------------------------- pure logic

fn patch(text: &str) -> git::FilePatch {
    git::parse_diff(text)
}

const TWO_HUNKS: &str = "--- a/f\n+++ b/f\n@@ -3,3 +3,3 @@\n c\n-old line\n+new line\n e\n\
@@ -10,2 +10,3 @@\n j\n+added\n k\n";

#[test]
fn rows_have_gaps_and_pairs() {
    let patch = patch(TWO_HUNKS);
    let rows = diffdoc::build_rows(&patch, 20, false, false, &HashSet::new());
    assert_eq!(rows[0], Row::Gap { index: 0, count: 2 });
    assert_eq!(rows[1], Row::Hunk(0));
    // Between the hunks: new lines 6..=9.
    assert!(rows.contains(&Row::Gap { index: 1, count: 4 }));
    // After the last hunk: new lines 13..=20.
    assert_eq!(*rows.last().unwrap(), Row::Gap { index: 2, count: 8 });
    assert_eq!(diffdoc::changes(&rows).len(), 2);

    let split = diffdoc::build_rows(&patch, 20, true, false, &HashSet::new());
    let pair = split
        .iter()
        .find_map(|r| match r {
            Row::Split(Some(a), Some(b)) if a.kind == LineKind::Removed => Some((*a, *b)),
            _ => None,
        })
        .unwrap();
    assert_eq!((pair.0.old, pair.1.new, pair.1.kind), (Some(4), Some(4), LineKind::Added));

    // The whole file: every new line once, old numbers shifted after the insert.
    let full = diffdoc::build_rows(&patch, 20, false, true, &HashSet::new());
    let new: Vec<u32> = full.iter().flat_map(|r| r.cells()).filter_map(|c| c.new).collect();
    assert_eq!(new, (1..=20).collect::<Vec<_>>());
    let last = full.last().unwrap().cells().next().unwrap();
    assert_eq!((last.old, last.new), (Some(19), Some(20)));
}

#[test]
fn change_navigation_wraps() {
    assert_eq!(diffdoc::step_change(0, None, true), None);
    assert_eq!(diffdoc::step_change(3, None, true), Some(0));
    assert_eq!(diffdoc::step_change(3, None, false), Some(2));
    assert_eq!(diffdoc::step_change(3, Some(2), true), Some(0));
    assert_eq!(diffdoc::step_change(3, Some(0), false), Some(2));
}

#[test]
fn selection_ignores_context_lines() {
    let patch = patch(TWO_HUNKS);
    let selected: BTreeSet<_> = [(0, 0), (0, 2), (1, 1), (1, 2)].into();
    let out = diffdoc::hunk_selection(&patch, &selected);
    assert_eq!(out.len(), 2);
    assert_eq!((out[0].hunk, out[0].lines.clone()), (0, Some(vec![2])));
    assert_eq!((out[1].hunk, out[1].lines.clone()), (1, Some(vec![1])));
}

#[test]
fn words_that_changed_are_marked() {
    let (a, b) = diffdoc::word_diff("let count = 10;", "let total = 10;");
    assert_eq!((&"let count = 10;"[a[0].clone()], a.len()), ("count", 1));
    assert_eq!((&"let total = 10;"[b[0].clone()], b.len()), ("total", 1));
    // Nothing in common: marking everything would not help.
    assert_eq!(diffdoc::word_diff("alpha beta", "gamma delta"), (vec![], vec![]));
    // Multi byte characters stay on boundaries.
    let (a, b) = diffdoc::word_diff("príliš žltý kôň", "príliš modrý kôň");
    assert_eq!(&"príliš žltý kôň"[a[0].clone()], "žltý");
    assert_eq!(&"príliš modrý kôň"[b[0].clone()], "modrý");
}

#[test]
fn highlighting_and_layout() {
    let lines: Vec<String> =
        ["/* start", "still comment */ let x = 1;", "\tfn é() {}\r"].map(String::from).into();
    let colors = highlight::highlight("src/a.rs", &lines, true).unwrap();
    assert_eq!(colors.len(), 3);
    // The comment color carries over to the second line.
    assert_eq!(colors[0][0].1, colors[1][0].1);
    assert!(colors[1].len() > 1);
    for path in ["a.cs", "a.ts", "a.tsx", "a.py", "a.json", "Cargo.toml", "x.csproj", "Dockerfile"] {
        assert!(highlight::highlight(path, &lines, false).is_some(), "{path}");
    }
    assert!(highlight::highlight("a.unknown-extension", &lines, false).is_none());

    let color = egui::Color32::WHITE;
    let job = code::line_job(&lines[2], Some(&colors[2]), &[1..3], color, color);
    assert_eq!(job.text, "    fn é() {}");
    // A mark inside a multi byte character must not panic.
    code::line_job("é", None, &[1..2], color, color);
}

const CONFLICT: &str = "a\n<<<<<<< HEAD\nours\n=======\ntheirs\n>>>>>>> other\nb\n\
<<<<<<< HEAD\nours\n=======\ntheirs\n>>>>>>> other\nc\n";

#[test]
fn merge_text_handling() {
    let doc = git::parse_conflicts(&CONFLICT.replace('\n', "\r\n"));
    let none = vec![Resolution::Unresolved; 2];
    let text = editor_text(&doc, &none);
    assert_eq!(text, CONFLICT);
    // Untouched results keep git's bytes, edited ones get CRLF back.
    assert_eq!(file_text(&doc, &none, None), CONFLICT.replace('\n', "\r\n"));
    assert_eq!(file_text(&doc, &none, Some("x\ny\n")), "x\r\ny\r\n");

    // Two identical conflicts: resolving the second leaves the first.
    let second = apply_in_text(&text, &doc, 1, &Resolution::Theirs).unwrap();
    assert!(second.starts_with("a\n<<<<<<< HEAD\n"));
    assert!(second.ends_with("b\ntheirs\nc\n"));
    let both = apply_in_text(&second, &doc, 0, &Resolution::Both).unwrap();
    assert_eq!(both, "a\nours\ntheirs\nb\ntheirs\nc\n");
    assert_eq!(apply_in_text(&both, &doc, 0, &Resolution::Ours), None);

    assert_eq!(result_line(&doc, &none, &text, false, 1), 7);
    let first_ours = [Resolution::Ours, Resolution::Unresolved];
    assert_eq!(result_line(&doc, &first_ours, "", false, 1), 3);

    let view = sides(&doc);
    assert_eq!(view.headers.len(), 2);
    assert_eq!(view.ours, ["a\r", "ours\r", "b\r", "ours\r", "c\r"]);
    assert_eq!(view.rows[view.headers[0]], MergeRow::Header(0));
}

fn commit(hash: &str, pushed: bool) -> RebaseCommit {
    RebaseCommit {
        hash: hash.into(),
        subject: hash.into(),
        message: format!("{hash} message"),
        author: "a".into(),
        date: String::new(),
        pushed,
    }
}

#[test]
fn rebase_plan_rules() {
    let original: Vec<String> = ["a", "b", "c"].map(String::from).into();
    let mut items: Vec<Item> =
        [("a", true), ("b", true), ("c", false)].map(|(h, p)| Item::new(commit(h, p))).into();
    assert_eq!(rewritten(&items, &original), (0, 0));
    assert_eq!(problem(&items), None);

    items[2].kind = Kind::Fixup;
    assert_eq!(rewritten(&items, &original), (1, 0));
    assert_eq!(move_item(&mut items, 2, 1), 1);
    assert_eq!(rewritten(&items, &original), (2, 1));
    items[0].kind = Kind::Drop;
    assert!(problem(&items).is_some(), "first kept commit is a fixup");
    items[1].kind = Kind::Reword;
    items[1].message = "  ".into();
    assert!(problem(&items).is_some());
    items[1].message = "new".into();
    assert_eq!(problem(&items), None);
    assert_eq!(steps(&items)[1].action, RebaseAction::Reword("new".into()));

    let mut list = vec![1, 2, 3, 4];
    assert_eq!(move_item(&mut list, 0, 4), 3);
    assert_eq!(list, [2, 3, 4, 1]);
    assert_eq!(move_item(&mut list, 3, 0), 0);
    assert_eq!(list, [1, 2, 3, 4]);
}

#[test]
fn blame_blocks() {
    assert_eq!(blame::block_starts(&["a", "a", "b", "a", "a"]), [0, 0, 2, 3, 3]);
    assert!(blame::uncommitted("0000000000000000000000000000000000000000"));
}

#[test]
fn tasks_report_panics_as_errors() {
    let ctx = egui::Context::default();
    let mut task: Task<()> = Task::default();
    task.start(&ctx, || panic!("boom"));
    let start = Instant::now();
    loop {
        if let Some(result) = task.poll() {
            assert!(result.is_err());
            break;
        }
        assert!(start.elapsed() < Duration::from_secs(10));
        std::thread::yield_now();
    }
}

// ------------------------------------------------------------- headless views

struct Repo(PathBuf);

impl Drop for Repo {
    fn drop(&mut self) {
        // git marks objects read only; failing to clean up is harmless.
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

impl Repo {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let name = format!(
            "nightgit-features-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::SeqCst)
        );
        let path = std::env::temp_dir().join(name);
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        let repo = Repo(path);
        repo.git(&["init", "-q", "-b", "main"]);
        for (key, value) in [
            ("user.name", "Tester"),
            ("user.email", "t@example.com"),
            ("core.autocrlf", "false"),
            ("commit.gpgsign", "false"),
            ("merge.conflictstyle", "merge"),
        ] {
            repo.git(&["config", key, value]);
        }
        repo
    }

    fn path(&self) -> PathBuf {
        self.0.clone()
    }

    fn git(&self, args: &[&str]) -> String {
        let out = Command::new("git").current_dir(&self.0).args(args).output().unwrap();
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    fn write(&self, path: &str, text: &str) {
        std::fs::write(self.0.join(path), text).unwrap();
    }

    fn read(&self, path: &str) -> String {
        std::fs::read_to_string(self.0.join(path)).unwrap()
    }

    fn commit(&self, path: &str, text: &str, message: &str) {
        self.write(path, text);
        self.git(&["add", "-A"]);
        self.git(&["commit", "-qm", message]);
    }
}

fn lines(count: usize) -> String {
    (1..=count).map(|i| format!("let value{i} = {i};\n")).collect()
}

/// Drives a view like the app would, remembering what was painted.
struct Harness {
    ctx: egui::Context,
    texts: Vec<(String, egui::Pos2)>,
    events: Vec<FeatureEvent>,
    /// When the last frame asked to be painted again.
    repaint: Duration,
}

impl Harness {
    fn new() -> Self {
        let ctx = egui::Context::default();
        crate::ui::fonts::install(&ctx);
        crate::theme::setup(&ctx);
        Self { ctx, texts: Vec::new(), events: Vec::new(), repaint: Duration::ZERO }
    }

    fn frame(&mut self, view: &mut dyn Feature, input: Vec<egui::Event>) {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1400.0, 900.0),
            )),
            events: input,
            ..Default::default()
        };
        let mut event = FeatureEvent::None;
        let mut output = self.ctx.run_ui(input, |ui| {
            let next = view.show(ui);
            if !matches!(next, FeatureEvent::None) {
                event = next;
            }
        });
        if !matches!(event, FeatureEvent::None) {
            self.events.push(event);
        }
        output.textures_delta.clear();
        self.repaint = output
            .viewport_output
            .values()
            .map(|v| v.repaint_delay)
            .min()
            .unwrap_or(Duration::MAX);
        self.texts.clear();
        for clipped in &output.shapes {
            collect(&clipped.shape, &mut self.texts);
        }
    }

    /// Run frames until the view has no background work, then a few more.
    fn settle<V: Feature>(&mut self, view: &mut V, idle: impl Fn(&V) -> bool) {
        let start = Instant::now();
        let mut calm = 0;
        while calm < 4 {
            self.frame(view, Vec::new());
            calm = if idle(view) { calm + 1 } else { 0 };
            assert!(start.elapsed() < Duration::from_secs(60), "view never became idle");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// An idle view must not keep the CPU busy.
    fn assert_calm(&mut self, view: &mut dyn Feature) {
        let calm = (0..20).any(|_| {
            self.frame(view, Vec::new());
            self.repaint > Duration::from_secs(1)
        });
        assert!(calm, "keeps repainting every {:?}", self.repaint);
    }

    fn shows(&self, text: &str) -> bool {
        self.texts.iter().any(|(t, _)| t.contains(text))
    }

    /// Click the middle of the first painted text equal to `label`.
    fn click(&mut self, view: &mut dyn Feature, label: &str) {
        let at = self
            .texts
            .iter()
            .find(|(t, _)| t == label)
            .unwrap_or_else(|| panic!("no \"{label}\" among {:?}", self.texts))
            .1;
        let button = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        self.frame(view, vec![egui::Event::PointerMoved(at)]);
        self.frame(view, vec![button(true)]);
        self.frame(view, vec![button(false)]);
    }

    fn key(&mut self, view: &mut dyn Feature, key: egui::Key) {
        let event = egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Default::default(),
        };
        self.frame(view, vec![event]);
    }
}

fn collect(shape: &egui::Shape, out: &mut Vec<(String, egui::Pos2)>) {
    match shape {
        egui::Shape::Text(t) => {
            let center = t.pos + t.galley.rect.center().to_vec2();
            out.push((t.galley.text().to_string(), center));
        }
        egui::Shape::Vec(list) => list.iter().for_each(|s| collect(s, out)),
        _ => {}
    }
}

fn modified(path: &str) -> FileChange {
    FileChange { path: path.into(), old_path: None, kind: ChangeKind::Modified }
}

#[test]
fn diff_tool_stages_a_hunk_and_discards_after_confirming() {
    let repo = Repo::new();
    repo.commit("a.rs", &lines(40), "first");
    let changed = lines(40)
        .replace("value3 = 3", "value3 = 300")
        .replace("value30 = 30", "value30 = 3000");
    repo.write("a.rs", &changed);

    let mut h = Harness::new();
    let mut view = DiffTool::working(repo.path(), modified("a.rs"), false, &h.ctx);
    h.settle(&mut view, DiffTool::idle);
    assert_eq!(view.loaded().unwrap().patch.hunks.len(), 2);
    assert!(view.is_colored());
    assert!(h.shows("let value3 = 300;"), "{:?}", h.texts);
    for (split, full) in [(true, false), (true, true), (false, true), (false, false)] {
        view.set_view(split, full);
        h.frame(&mut view, Vec::new());
        assert!(h.shows("let value3 = 300;"), "split={split} full={full}");
    }
    h.key(&mut view, egui::Key::F7);
    h.frame(&mut view, Vec::new());
    assert!(h.shows("1/2"));
    h.assert_calm(&mut view);

    h.click(&mut view, "Stage hunk");
    h.settle(&mut view, DiffTool::idle);
    assert!(repo.git(&["diff", "--cached"]).contains("value3 = 300"));
    assert!(!repo.git(&["diff", "--cached"]).contains("value30 = 3000"));
    assert!(h.events.iter().any(|e| matches!(e, FeatureEvent::Changed)));

    // Discard asks first and does nothing until confirmed.
    h.click(&mut view, "Discard hunk");
    h.frame(&mut view, Vec::new());
    assert_eq!(repo.read("a.rs"), changed);
    h.click(&mut view, "Discard");
    h.settle(&mut view, DiffTool::idle);
    assert_eq!(repo.read("a.rs"), lines(40).replace("value3 = 3;", "value3 = 300;"));
}

#[test]
fn diff_tool_stages_a_clicked_line() {
    let repo = Repo::new();
    repo.commit("a.txt", "one\ntwo\n", "first");
    repo.write("a.txt", "one\ntwo\nthree\nfour\n");
    let mut h = Harness::new();
    let mut view = DiffTool::working(repo.path(), modified("a.txt"), false, &h.ctx);
    h.settle(&mut view, DiffTool::idle);
    h.click(&mut view, "four");
    h.frame(&mut view, Vec::new());
    h.click(&mut view, "Stage lines");
    h.settle(&mut view, DiffTool::idle);
    assert_eq!(repo.git(&["show", ":a.txt"]), "one\ntwo\nfour\n");
}

#[test]
fn diff_tool_resolves_remote_urls() {
    let repo = Repo::new();
    repo.commit("a.txt", "one\ntwo\n", "first");
    let branch = repo.git(&["rev-parse", "--abbrev-ref", "HEAD"]).trim().to_string();
    repo.write("a.txt", "one\ntwo\nthree\n");

    let mut h = Harness::new();
    let mut view = DiffTool::working(repo.path(), modified("a.txt"), false, &h.ctx);
    h.settle(&mut view, DiffTool::idle);
    assert!(view.loaded().unwrap().remote_url("a.txt", Some((2, 3))).is_none());

    repo.git(&["remote", "add", "origin", "https://github.com/org/app.git"]);
    view.refresh();
    h.settle(&mut view, DiffTool::idle);
    assert_eq!(
        view.loaded().unwrap().remote_url("a.txt", Some((2, 3))),
        Some((
            "GitHub",
            format!("https://github.com/org/app/blob/{branch}/a.txt#L2-L3"),
        ))
    );

    repo.git(&[
        "remote",
        "set-url",
        "origin",
        "https://dev.azure.com/myorg/MyProj/_git/myrepo",
    ]);
    view.refresh();
    h.settle(&mut view, DiffTool::idle);
    assert_eq!(
        view.loaded().unwrap().remote_url("a.txt", Some((2, 3))),
        Some((
            "Azure DevOps",
            format!(
                "https://dev.azure.com/myorg/MyProj/_git/myrepo?path=%2Fa.txt&version=GB{branch}&line=2&lineEnd=3&lineStartColumn=1&lineEndColumn=1&lineStyle=plain"
            ),
        ))
    );
}

#[test]
fn diff_tool_handles_binary_files() {
    let repo = Repo::new();
    repo.commit("b.bin", "a\0b", "first");
    repo.write("b.bin", "a\0bc");
    let mut h = Harness::new();
    let mut view = DiffTool::working(repo.path(), modified("b.bin"), false, &h.ctx);
    h.settle(&mut view, DiffTool::idle);
    assert!(h.shows("Binary file"));
}

#[test]
fn diff_tool_handles_ico_images() {
    let encode_ico = |rgba: [u8; 4]| -> Vec<u8> {
        let img = image::RgbaImage::from_pixel(2, 2, image::Rgba(rgba));
        let mut buf = std::io::Cursor::new(Vec::new());
        img.write_to(&mut buf, image::ImageFormat::Ico).unwrap();
        buf.into_inner()
    };
    let repo = Repo::new();
    std::fs::write(repo.path().join("icon.ico"), encode_ico([255, 0, 0, 255])).unwrap();
    repo.git(&["add", "icon.ico"]);
    repo.git(&["commit", "-qm", "first"]);
    std::fs::write(repo.path().join("icon.ico"), encode_ico([0, 255, 0, 255])).unwrap();

    let mut h = Harness::new();
    let mut view = DiffTool::working(repo.path(), modified("icon.ico"), false, &h.ctx);
    h.settle(&mut view, DiffTool::idle);
    assert!(!h.shows("Binary file"));
    assert!(h.shows("2×2"));
}

/// main and side change the same line.
fn conflicted_repo() -> Repo {
    let repo = Repo::new();
    repo.commit("f.txt", "a\nbase\nz\n", "base");
    repo.git(&["checkout", "-qb", "side"]);
    repo.commit("f.txt", "a\ntheirs\nz\n", "side change");
    repo.git(&["checkout", "-q", "main"]);
    repo.commit("f.txt", "a\nours\nz\n", "main change");
    repo
}

#[test]
fn conflict_editor_resolves_and_commits_the_merge() {
    let repo = conflicted_repo();
    repo.git(&["merge", "side"]);
    let mut h = Harness::new();
    let mut view = ConflictEditor::new(repo.path(), None, &h.ctx);
    h.settle(&mut view, ConflictEditor::idle);
    assert_eq!(view.selected(), Some("f.txt"));
    assert!(h.shows("Conflict 1 of 1"), "{:?}", h.texts);
    h.assert_calm(&mut view);

    // Saving with markers left only asks.
    view.save_current();
    h.frame(&mut view, Vec::new());
    assert!(view.asking());
    h.frame(&mut view, Vec::new());
    h.frame(&mut view, Vec::new());
    h.click(&mut view, "Cancel");
    assert!(repo.read("f.txt").contains("<<<<<<<"));

    h.frame(&mut view, Vec::new());
    h.click(&mut view, "Theirs");
    h.frame(&mut view, Vec::new());
    assert!(h.shows("using theirs"));
    view.save_current();
    h.settle(&mut view, ConflictEditor::idle);
    assert_eq!(repo.read("f.txt"), "a\ntheirs\nz\n");
    assert_eq!(view.remaining(), 0);
    assert!(h.shows("All conflicts are resolved"));
    view.continue_now();
    h.settle(&mut view, ConflictEditor::idle);
    assert!(git::operation_state(&repo.path()).is_none());
    assert_eq!(repo.git(&["rev-list", "--merges", "--count", "HEAD"]).trim(), "1");
}

#[test]
fn conflict_editor_does_not_overwrite_outside_changes() {
    let repo = conflicted_repo();
    repo.git(&["merge", "side"]);
    let mut h = Harness::new();
    let mut view = ConflictEditor::new(repo.path(), None, &h.ctx);
    h.settle(&mut view, ConflictEditor::idle);
    view.choose_current(Resolution::Ours);
    // Somebody else (an agent) rewrites the file meanwhile.
    repo.write("f.txt", "agent\n");
    view.save_current();
    h.settle(&mut view, ConflictEditor::idle);
    assert_eq!(repo.read("f.txt"), "agent\n");
    assert!(h.events.iter().any(|e| matches!(e, FeatureEvent::Toast { error: true, .. })));
}

#[test]
fn conflict_editor_offers_whole_file_choices_for_deletions() {
    let repo = Repo::new();
    repo.commit("f.txt", "a\n", "base");
    repo.git(&["checkout", "-qb", "side"]);
    repo.commit("f.txt", "changed\n", "change");
    repo.git(&["checkout", "-q", "main"]);
    repo.git(&["rm", "-q", "f.txt"]);
    repo.git(&["commit", "-qm", "delete"]);
    repo.git(&["merge", "side"]);
    let mut h = Harness::new();
    let mut view = ConflictEditor::new(repo.path(), None, &h.ctx);
    h.settle(&mut view, ConflictEditor::idle);
    assert!(h.shows("Deleted on our side"), "{:?}", h.texts);
    h.click(&mut view, "Keep theirs  (side)");
    h.settle(&mut view, ConflictEditor::idle);
    assert_eq!(repo.read("f.txt"), "changed\n");
    assert_eq!(view.remaining(), 0);
}

#[test]
fn rebase_editor_squashes_and_reports_conflicts() {
    let repo = Repo::new();
    repo.commit("f.txt", "1\n", "one");
    let base = repo.git(&["rev-parse", "HEAD"]).trim().to_string();
    repo.commit("f.txt", "2\n", "two");
    repo.commit("g.txt", "g\n", "three");

    let mut h = Harness::new();
    let mut view = RebaseEditor::new(repo.path(), base.clone(), &h.ctx);
    h.settle(&mut view, RebaseEditor::idle);
    assert_eq!(view.item_count(), 2);
    h.assert_calm(&mut view);
    view.choose(1, Kind::Fixup);
    h.frame(&mut view, Vec::new());
    view.start_confirmed();
    h.settle(&mut view, RebaseEditor::idle);
    assert_eq!(repo.git(&["rev-list", "--count", "HEAD"]).trim(), "2");
    assert!(h.events.iter().any(|e| matches!(e, FeatureEvent::Close)));

    // Dropping a commit that the next one builds on stops with conflicts.
    repo.commit("f.txt", "3\n", "four");
    let mut view = RebaseEditor::new(repo.path(), base, &h.ctx);
    h.settle(&mut view, RebaseEditor::idle);
    view.choose(0, Kind::Drop);
    view.start_confirmed();
    h.settle(&mut view, RebaseEditor::idle);
    assert!(view.stopped_on_conflicts());
    assert!(h.shows("Rebase stopped"));
    repo.git(&["rebase", "--abort"]);
}

#[test]
fn history_blame_and_reflog() {
    let repo = Repo::new();
    repo.commit("a.rs", &lines(3), "first");
    repo.git(&["mv", "a.rs", "b.rs"]);
    repo.git(&["commit", "-qm", "rename"]);
    repo.commit("b.rs", &lines(4), "add a line");

    let mut h = Harness::new();
    let mut history = HistoryView::new(repo.path(), "b.rs".into(), &h.ctx);
    h.settle(&mut history, HistoryView::idle);
    assert_eq!(history.revisions(), 3);
    h.assert_calm(&mut history);
    assert!(h.shows("let value4 = 4;"), "{:?}", h.texts);
    h.key(&mut history, egui::Key::ArrowDown);
    h.settle(&mut history, HistoryView::idle);
    assert!(h.shows("rename from a.rs"), "{:?}", h.texts);

    let mut blame = BlameView::new(repo.path(), "b.rs".into(), None, &h.ctx);
    h.settle(&mut blame, BlameView::idle);
    assert_eq!(blame.line_count(), 4);
    h.assert_calm(&mut blame);
    blame.blame_previous(3);
    h.settle(&mut blame, BlameView::idle);
    assert_eq!(blame.line_count(), 3);

    let mut reflog = ReflogView::new(repo.path(), &h.ctx);
    h.settle(&mut reflog, ReflogView::idle);
    assert_eq!(reflog.entry_count(), 3);
    h.assert_calm(&mut reflog);
    reflog.select(1);
    h.frame(&mut reflog, Vec::new());
    assert!(h.shows("Create branch here"));
    repo.write("untracked.txt", "keep me\n");
    reflog.restore_keep(1);
    h.settle(&mut reflog, ReflogView::idle);
    assert_eq!(repo.git(&["log", "-1", "--format=%s"]).trim(), "rename");
    assert_eq!(repo.read("untracked.txt"), "keep me\n");
}

#[test]
fn missing_repository_is_an_error_not_a_crash() {
    let missing = Path::new("Z:/does/not/exist").to_path_buf();
    let mut h = Harness::new();
    let mut view = ReflogView::new(missing.clone(), &h.ctx);
    h.settle(&mut view, ReflogView::idle);
    assert!(h.shows("Could not read the reflog"));
    let mut view = DiffTool::working(missing, modified("a"), false, &h.ctx);
    h.settle(&mut view, DiffTool::idle);
}
