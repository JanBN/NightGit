//! Branches, merging, conflicts, worktrees, stashes, partial staging, history.
use super::*;

/// main and side both change `f.txt`; HEAD is main.
fn diverged(r: &Path, base: &str, ours: &str, theirs: &str) {
    init(r);
    put(r, "f.txt", base);
    commit_all(r, "base");
    create_branch(r, "side", "").unwrap();
    put(r, "f.txt", theirs);
    commit_all(r, "theirs change");
    checkout(r, "main").unwrap();
    put(r, "f.txt", ours);
    commit_all(r, "ours change");
}

fn with_remote(t: &Temp) -> (PathBuf, PathBuf) {
    let bare = t.0.join("o.git");
    let work = t.0.join("work dir");
    fs::create_dir_all(&bare).unwrap();
    git(&bare, &["init", "-q", "--bare", "-b", "main"]);
    init(&work);
    put(&work, "f.txt", "1\n");
    commit_all(&work, "one");
    add_remote(&work, "origin", bare.to_str().unwrap()).unwrap();
    push(&work).unwrap();
    (bare, work)
}

#[test]
fn branch_listing_upstream_and_compare() {
    let t = Temp::new("branches");
    let (_bare, r) = with_remote(&t);
    create_branch_only(&r, "idle", "").unwrap();
    assert_eq!(status(&r).unwrap().branch, "main");

    create_branch(&r, "feature", "").unwrap();
    put(&r, "new ž.txt", "x\n");
    commit_all(&r, "Pridaný súbor");
    publish_branch(&r, "feature", "origin").unwrap();
    put(&r, "f.txt", "2\n");
    commit_all(&r, "local only");
    checkout(&r, "main").unwrap();
    let wt = t.0.join("wt idle");
    add_worktree(&r, &wt, &WorktreeTarget::Branch("idle".into())).unwrap();

    let list = branch_details(&r).unwrap();
    let get = |n: &str| list.iter().find(|b| b.name == n).unwrap_or_else(|| panic!("{n}"));
    let f = get("feature");
    assert_eq!((f.upstream.as_deref(), f.ahead, f.behind, f.gone), (Some("origin/feature"), 1, 0, false));
    assert_eq!((f.merged, f.head_ahead, f.head_behind), (false, 2, 0));
    assert_eq!((f.subject.as_str(), f.author.as_str()), ("local only", "Jožko Mrkvička"));
    assert!(f.timestamp > 0 && f.date.split(' ').count() == 4 && f.hash.len() == 40);
    assert!(f.worktree.is_none());
    assert!(get("idle").merged && get("idle").worktree.as_ref().unwrap().ends_with("wt idle"));
    assert!(get("main").is_current && get("origin/feature").is_remote);

    set_upstream(&r, "idle", "origin/main").unwrap();
    assert_eq!(
        branch_details(&r).unwrap().iter().find(|b| b.name == "idle").unwrap().upstream.as_deref(),
        Some("origin/main")
    );
    unset_upstream(&r, "idle").unwrap();
    delete_remote_branch(&r, "origin/feature").unwrap();
    let list = branch_details(&r).unwrap();
    assert!(list.iter().find(|b| b.name == "feature").unwrap().gone);

    put(&r, "main.txt", "m\n");
    commit_all(&r, "main moved");
    let c = compare(&r, "main", "feature", true).unwrap();
    assert!(c.merge_base.is_some());
    assert_eq!((c.only_left.len(), c.only_right.len(), c.files.len()), (1, 2, 2));
    assert!(compare_diff(&r, "main", "feature", true, entry(&c.files, "f.txt")).unwrap().contains("+2"));
    let direct = compare(&r, "main", "feature", false).unwrap();
    assert_eq!(direct.files.len(), 3);
    assert!(compare(&r, "--all", "main", true).is_err());
}

#[test]
fn checkout_carrying_changes() {
    let t = Temp::new("carry");
    let r = t.0.as_path();
    init(r);
    put(r, "f.txt", "a\nb\nc\nd\ne\nf\ng\nh\n");
    commit_all(r, "base");
    assert_eq!(checkout_with_stash(r, "main").unwrap(), CheckoutOutcome::Switched);
    create_branch(r, "other", "").unwrap();
    put(r, "f.txt", "A\nb\nc\nd\ne\nf\ng\nh\n");
    commit_all(r, "top changed");
    checkout(r, "main").unwrap();

    // A change elsewhere in the same file: plain checkout refuses, this works.
    put(r, "f.txt", "a\nb\nc\nd\ne\nf\ng\nH\n");
    put(r, "untracked", "u");
    assert!(checkout(r, "other").is_err());
    assert_eq!(checkout_with_stash(r, "other").unwrap(), CheckoutOutcome::Reapplied);
    assert_eq!(get(r, "f.txt"), "A\nb\nc\nd\ne\nf\ng\nH\n");
    assert!(stashes(r).unwrap().is_empty() && r.join("untracked").exists());

    // Unknown target: everything stays as it was.
    assert!(checkout_with_stash(r, "nope").is_err());
    assert_eq!(get(r, "f.txt"), "A\nb\nc\nd\ne\nf\ng\nH\n");
    assert!(stashes(r).unwrap().is_empty());

    git(r, &["checkout", "-q", "f.txt"]);
    fs::remove_file(r.join("untracked")).unwrap();
    put(r, "f.txt", "conflicting\nb\nc\nd\ne\nf\ng\nh\n");
    let outcome = checkout_with_stash(r, "main").unwrap();
    assert_eq!(outcome, CheckoutOutcome::Conflicts(vec!["f.txt".into()]));
    assert_eq!(stashes(r).unwrap().len(), 1, "stash kept");
    assert_eq!(conflict_labels(r).theirs, "stashed changes");
    reset_conflicts(r).unwrap();
    assert_eq!(status(r).unwrap().change_count(), 0);
}

#[test]
fn merge_modes_and_preview() {
    let t = Temp::new("modes");
    let r = t.0.as_path();
    init(r);
    put(r, "f.txt", "base\n");
    commit_all(r, "base");
    let base = head(r);
    create_branch(r, "side", "").unwrap();
    put(r, "s.txt", "s\n");
    commit_all(r, "side");
    checkout(r, "main").unwrap();

    let p = preview_merge(r, "side").unwrap();
    assert!(p.can_fast_forward && !p.up_to_date && p.conflicts.is_empty());
    assert_eq!(p.files[0].path, "s.txt");
    let with = |mode, no_commit| MergeOptions { mode, no_commit, message: None };

    assert_eq!(merge_with(r, "side", &with(MergeMode::Default, false)).unwrap(), MergeOutcome::FastForwarded);
    assert_eq!(merge_with(r, "side", &with(MergeMode::Default, false)).unwrap(), MergeOutcome::UpToDate);
    assert!(preview_merge(r, "side").unwrap().up_to_date);

    reset(r, &base, ResetMode::Hard).unwrap();
    let options = MergeOptions {
        mode: MergeMode::NoFastForward,
        no_commit: false,
        message: Some("Zlúčenie side".into()),
    };
    assert_eq!(merge_with(r, "side", &options).unwrap(), MergeOutcome::Merged);
    assert_eq!(commit_message(r, "HEAD").unwrap(), "Zlúčenie side");

    reset(r, &base, ResetMode::Hard).unwrap();
    assert_eq!(merge_with(r, "side", &with(MergeMode::Squash, false)).unwrap(), MergeOutcome::Staged);
    assert_eq!(operation_in_progress(r), None);
    assert!(pending_commit_message(r).unwrap().contains("side"));
    assert_eq!(status(r).unwrap().staged.len(), 1);

    reset(r, &base, ResetMode::Hard).unwrap();
    assert_eq!(merge_with(r, "side", &with(MergeMode::NoFastForward, true)).unwrap(), MergeOutcome::Staged);
    assert_eq!(operation_in_progress(r), Some("merge"));
    continue_operation(r).unwrap();
    assert_eq!(operation_in_progress(r), None);

    reset(r, &base, ResetMode::Hard).unwrap();
    put(r, "m.txt", "m\n");
    commit_all(r, "main");
    assert!(merge_with(r, "side", &with(MergeMode::FastForwardOnly, false)).is_err());
    assert!(merge_with(r, "nothing", &with(MergeMode::Default, false)).is_err());
}

#[test]
fn preview_reports_conflicts_without_touching_anything() {
    let t = Temp::new("preview");
    let r = t.0.as_path();
    diverged(r, "base\n", "ours\n", "theirs\n");
    put(r, "dirty.txt", "x");
    let before = (head(r), status(r).unwrap().unstaged);
    let p = preview_merge(r, "side").unwrap();
    assert_eq!(p.conflicts.len(), 1);
    assert_eq!(p.conflicts[0].path, "f.txt");
    assert!(p.conflicts[0].kind.contains("contents"), "{:?}", p.conflicts[0]);
    assert!(!p.can_fast_forward);
    assert_eq!((head(r), status(r).unwrap().unstaged), before);
    assert_eq!(get(r, "f.txt"), "ours\n");
}

#[test]
fn resolve_hunks_preserving_crlf_bom_and_missing_newline() {
    let t = Temp::new("hunks");
    let r = t.0.as_path();
    let v = |a: &str, z: &str| format!("\u{feff}{a}\r\n1\r\n2\r\n3\r\n4\r\n5\r\n{z}");
    diverged(r, &v("a", "z"), &v("OURS-a", "OURS-z"), &v("THEIRS-a", "THEIRS-z"));
    let outcome = merge_with(r, "side", &MergeOptions::default()).unwrap();
    assert_eq!(outcome, MergeOutcome::Conflicts(vec!["f.txt".into()]));

    let state = operation_state(r).unwrap();
    assert_eq!((state.kind, state.unresolved, state.step), ("merge", 1, None));
    assert_eq!((state.labels.ours.as_str(), state.labels.theirs.as_str()), ("main", "side"));
    assert!(!state.labels.swapped && state.message.unwrap().starts_with("Merge branch"));
    assert!(continue_operation(r).unwrap_err().contains("f.txt"));
    assert!(skip_operation(r).is_err());

    let doc = load_conflict(r, "f.txt").unwrap();
    assert!(doc.bom && doc.crlf && doc.ours_no_eol && doc.theirs_no_eol);
    assert_eq!(doc.hunk_count(), 2);
    // Nothing chosen: byte for byte what git wrote.
    assert_eq!(doc.resolve(&[]), get(r, "f.txt"));
    use Resolution::*;
    assert_eq!(doc.resolve(&[Ours, Ours]), v("OURS-a", "OURS-z"));
    assert_eq!(doc.resolve(&[Theirs, Theirs]), v("THEIRS-a", "THEIRS-z"));
    assert_eq!(
        doc.resolve(&[Both, Custom("x\ny".into())]),
        v("OURS-a\r\nTHEIRS-a", "x\r\ny")
    );
    assert!(has_conflict_markers(&doc.resolve(&[Ours])));
    assert_eq!(files_with_markers(r, &["f.txt".into()]), ["f.txt"]);

    // diff3 markers expose the common ancestor.
    restore_conflict(r, "f.txt", true).unwrap();
    let doc = load_conflict(r, "f.txt").unwrap();
    assert_eq!(doc.hunks().next().unwrap().base.as_deref(), Some("a\r\n"));
    assert!(doc.hunks().last().unwrap().base.as_deref().unwrap().starts_with('z'));

    let text = doc.resolve(&[Theirs, Ours]);
    resolve_with_text(r, "f.txt", &text).unwrap();
    assert!(conflicts(r).unwrap().is_empty());
    assert_eq!(fs::read(r.join("f.txt")).unwrap(), v("THEIRS-a", "OURS-z").into_bytes());
    // And the resolution can be undone.
    restore_conflict(r, "f.txt", false).unwrap();
    assert_eq!(conflicts(r).unwrap().len(), 1);
    resolve_with_text(r, "f.txt", &text).unwrap();
    continue_operation(r).unwrap();
    assert_eq!(operation_in_progress(r), None);
}

#[test]
fn parser_edge_cases() {
    let text = "Title\n=======\n<<<<<<< not closed\nx\n";
    let doc = parse_conflicts(text);
    assert_eq!(doc.hunk_count(), 0);
    assert_eq!(doc.resolve(&[]), text);
    assert!(!has_conflict_markers("Heading\n=======\n<<<<<<<<<< long\n"));

    // A byte order mark at the start of the file, or inside a first-line conflict.
    for text in [
        "\u{feff}a\n<<<<<<< x\nb\n=======\nc\n>>>>>>> y\n",
        "<<<<<<< x\n\u{feff}b\n=======\n\u{feff}c\n>>>>>>> y\n",
    ] {
        let doc = parse_conflicts(text);
        assert!(doc.bom);
        assert_eq!(doc.resolve(&[]), text);
        assert!(doc.resolve(&[Resolution::Custom("q".into())]).starts_with('\u{feff}'));
        assert_eq!(doc.resolve(&[Resolution::Theirs]).matches('\u{feff}').count(), 1);
    }

    let text = "<<<<<<< HEAD\n=======\nnew\n>>>>>>> side\ntail";
    let doc = parse_conflicts(text);
    let h = doc.hunks().next().unwrap();
    assert_eq!((h.ours.as_str(), h.theirs.as_str(), h.theirs_label.as_str()), ("", "new\n", "side"));
    assert_eq!(doc.resolve(&[Resolution::Ours]), "tail");
    assert_eq!(doc.resolve(&[Resolution::Theirs]), "new\ntail");
}

#[test]
fn delete_binary_and_add_conflicts() {
    let t = Temp::new("kinds");
    let r = t.0.as_path();
    init(r);
    put(r, "del by us.txt", "base\n");
    put(r, "del by them.txt", "base\n");
    fs::write(r.join("bin.dat"), b"\0base").unwrap();
    commit_all(r, "base");
    create_branch(r, "side", "").unwrap();
    put(r, "del by us.txt", "changed\n");
    fs::remove_file(r.join("del by them.txt")).unwrap();
    fs::write(r.join("bin.dat"), b"\0theirs").unwrap();
    put(r, "added ž.txt", "theirs\n");
    commit_all(r, "side");
    checkout(r, "main").unwrap();
    fs::remove_file(r.join("del by us.txt")).unwrap();
    put(r, "del by them.txt", "changed\n");
    fs::write(r.join("bin.dat"), b"\0ours").unwrap();
    put(r, "added ž.txt", "ours\n");
    commit_all(r, "main");
    assert!(merge(r, "side").is_err());

    let list = conflicts(r).unwrap();
    let c = |p: &str| list.iter().find(|c| c.path == p).unwrap();
    assert_eq!(c("del by us.txt").kind, ConflictKind::DeletedByUs);
    assert_eq!(c("del by them.txt").kind, ConflictKind::DeletedByThem);
    assert_eq!(c("added ž.txt").kind, ConflictKind::BothAdded);
    assert_eq!(c("bin.dat").kind, ConflictKind::BothModified);
    assert!(c("bin.dat").binary && !c("added ž.txt").binary);
    assert!(load_conflict(r, "bin.dat").is_err());
    let v = conflict_versions(r, "bin.dat").unwrap();
    assert_eq!((v.base.unwrap(), v.theirs.unwrap()), (b"\0base".to_vec(), b"\0theirs".to_vec()));

    take_side(r, "bin.dat", Side::Theirs).unwrap();
    assert_eq!(fs::read(r.join("bin.dat")).unwrap(), b"\0theirs");
    take_side(r, "del by us.txt", Side::Ours).unwrap();
    assert!(!r.join("del by us.txt").exists());
    take_side(r, "del by them.txt", Side::Ours).unwrap();
    assert_eq!(get(r, "del by them.txt"), "changed\n");
    take_side(r, "added ž.txt", Side::Theirs).unwrap();
    assert_eq!(get(r, "added ž.txt"), "theirs\n");
    assert!(conflicts(r).unwrap().is_empty());
    continue_operation(r).unwrap();
}

#[test]
fn rebase_swaps_sides_and_can_skip() {
    let t = Temp::new("rebase");
    let r = t.0.as_path();
    diverged(r, "base\n", "ours\n", "theirs\n");
    checkout(r, "side").unwrap();
    assert!(rebase(r, "main").is_err());
    let state = operation_state(r).unwrap();
    assert_eq!((state.kind, state.step), ("rebase", Some((1, 1))));
    assert!(state.labels.swapped);
    assert!(state.labels.ours.starts_with("main"), "{}", state.labels.ours);
    assert!(state.labels.theirs.starts_with("side:") && state.labels.theirs.contains("theirs change"));
    assert_eq!(load_conflict(r, "f.txt").unwrap().hunks().next().unwrap().ours, "ours\n");
    skip_operation(r).unwrap();
    assert_eq!(operation_in_progress(r), None);

    git(r, &["reset", "-q", "--hard", "ORIG_HEAD"]);
    assert!(rebase(r, "main").is_err());
    take_side(r, "f.txt", Side::Theirs).unwrap();
    continue_operation(r).unwrap();
    assert_eq!(operation_in_progress(r), None);
    assert_eq!(get(r, "f.txt"), "theirs\n");
}

#[test]
fn worktree_lifecycle() {
    let t = Temp::new("worktrees");
    let (_bare, r) = with_remote(&t);
    git(&r, &["push", "-q", "origin", "main:remote-only"]);
    git(&r, &["fetch", "-q"]);
    let a = t.0.join("strom ž & a");
    let b = t.0.join("b");
    let c = t.0.join("c");
    add_worktree(&r, &a, &WorktreeTarget::NewBranch { name: "wa".into(), start: String::new() }).unwrap();
    add_worktree(&r, &b, &WorktreeTarget::Branch("origin/remote-only".into())).unwrap();
    add_worktree(&r, &c, &WorktreeTarget::Detached("HEAD".into())).unwrap();
    put(&a, "x", "x");
    put(&a, "f.txt", "changed\n");

    let list = worktrees(&r).unwrap();
    assert_eq!(list.len(), 4);
    let find = |p: &Path| list.iter().find(|w| w.path.file_name() == p.file_name()).unwrap();
    assert!(list[0].is_main && list[0].is_current && list[0].branch.as_deref() == Some("main"));
    assert_eq!((find(&a).branch.as_deref(), find(&a).dirty), (Some("wa"), Some(2)));
    assert_eq!(find(&b).branch.as_deref(), Some("remote-only"));
    assert!(find(&c).detached && find(&c).head.len() == 40 && find(&c).dirty == Some(0));
    assert!(worktrees(&a).unwrap().iter().find(|w| w.is_current).unwrap().branch.as_deref() == Some("wa"));

    lock_worktree(&r, &a, "agent pracuje").unwrap();
    assert!(worktrees(&r).unwrap().iter().any(|w| w.locked.as_deref() == Some("agent pracuje")));
    assert!(remove_worktree(&r, &a, true).is_err());
    unlock_worktree(&r, &a).unwrap();
    assert!(remove_worktree(&r, &a, false).is_err(), "dirty");
    remove_worktree(&r, &a, true).unwrap();
    fs::remove_dir_all(&b).unwrap();
    assert!(worktrees(&r).unwrap().iter().any(|w| w.prunable.is_some() && w.dirty.is_none()));
    prune_worktrees(&r).unwrap();
    assert_eq!(worktrees(&r).unwrap().len(), 2);
}

#[test]
fn stash_list_operations() {
    let t = Temp::new("stash");
    let r = t.0.as_path();
    init(r);
    put(r, "a.txt", "a\n");
    put(r, "[b].txt", "b\n");
    put(r, "b.txt", "b\n");
    commit_all(r, "base");
    assert!(stashes(r).unwrap().is_empty());
    assert_eq!(stash_save(r, &StashOptions::default()).unwrap(), None);

    // Selected paths only, literally.
    put(r, "a.txt", "a2\n");
    put(r, "[b].txt", "b2\n");
    put(r, "b.txt", "b2\n");
    let only = StashOptions {
        message: "len zátvorky".into(),
        paths: vec!["[b].txt".into()],
        ..Default::default()
    };
    let first = stash_save(r, &only).unwrap().unwrap();
    assert_eq!(get(r, "[b].txt"), "b\n");
    assert_eq!(status(r).unwrap().unstaged.len(), 2);

    put(r, "new.txt", "n\n");
    stage(r, &s(&["a.txt"])).unwrap();
    let all = StashOptions { include_untracked: true, keep_index: true, ..Default::default() };
    let second = stash_save(r, &all).unwrap().unwrap();
    assert_eq!(get(r, "a.txt"), "a2\n", "index kept");

    let list = stashes(r).unwrap();
    assert_eq!(list.len(), 2);
    assert_eq!((list[0].index, list[0].hash.as_str()), (0, second.as_str()));
    assert_eq!(list[1].message, "len zátvorky");
    assert_eq!(list[1].branch.as_deref(), Some("main"));

    let files = stash_files(r, &second).unwrap();
    assert_eq!(files.len(), 3);
    assert_eq!(entry(&files, "new.txt").kind, ChangeKind::Untracked);
    assert!(stash_diff(r, &second, entry(&files, "new.txt")).unwrap().contains("+n"));
    assert!(stash_diff(r, &second, entry(&files, "b.txt")).unwrap().contains("+b2"));

    // Renaming keeps the commit and the branch; the entry moves to the top.
    stash_rename(r, 1, &first, "  nové meno  ").unwrap();
    let list = stashes(r).unwrap();
    assert_eq!(list.len(), 2);
    assert_eq!((list[0].hash.as_str(), list[0].message.as_str()), (first.as_str(), "nové meno"));
    assert_eq!(list[0].branch.as_deref(), Some("main"));
    assert_eq!(list[1].hash, second);
    assert!(stash_rename(r, 0, &first, "  ").is_err());
    assert!(stash_rename(r, 1, &first, "stale").is_err());
    // Put the original order back for the checks below.
    stash_rename(r, 1, &second, "druhý").unwrap();
    let list = stashes(r).unwrap();
    assert_eq!((list[0].hash.as_str(), list[1].hash.as_str()), (second.as_str(), first.as_str()));

    // A stale index is refused.
    assert!(stash_drop(r, 0, &first).is_err());
    assert!(stash_apply(r, 1, &second).is_err());
    assert_eq!(stashes(r).unwrap().len(), 2);

    git(r, &["reset", "-q", "--hard"]);
    assert_eq!(stash_apply(r, 1, &first).unwrap(), StashOutcome::Applied);
    assert_eq!(get(r, "[b].txt"), "b2\n");
    git(r, &["reset", "-q", "--hard"]);
    assert_eq!(stash_pop_at(r, 1, &first).unwrap(), StashOutcome::Applied);
    assert_eq!(stashes(r).unwrap().len(), 1);
    git(r, &["reset", "-q", "--hard"]);
    stash_branch(r, "from-stash", 0, &second).unwrap();
    assert_eq!(status(r).unwrap().branch, "from-stash");
    assert!(stashes(r).unwrap().is_empty() && r.join("new.txt").exists());
}

const TEN: &str = "1\n2\n3\n4\n5\n6\n7\n8\n9\n10\n11\n12\n13\n14\n15\n";

fn pick(patch: &FilePatch, want: &[&str]) -> Vec<HunkSelection> {
    patch
        .hunks
        .iter()
        .enumerate()
        .filter_map(|(hunk, h)| {
            let lines: Vec<usize> = (0..h.lines.len())
                .filter(|&i| {
                    let l = &h.lines[i];
                    let sign = match l.kind {
                        LineKind::Added => "+",
                        LineKind::Removed => "-",
                        LineKind::Context => " ",
                    };
                    want.contains(&format!("{sign}{}", l.text.trim_end()).as_str())
                })
                .collect();
            (!lines.is_empty()).then_some(HunkSelection { hunk, lines: Some(lines) })
        })
        .collect()
}

fn index_text(r: &Path, path: &str) -> String {
    git(r, &["show", &format!(":{path}")])
}

#[test]
fn partial_staging() {
    let t = Temp::new("partial");
    let r = t.0.as_path();
    init(r);
    let name = "súbor s medzerou.txt";
    put(r, name, TEN);
    commit_all(r, "base");
    let changed = TEN.replace("\n2\n", "\ntwo\nextra\n").replace("\n14\n", "\nfourteen\n");
    put(r, name, &changed);
    let modified = || entry(&status(r).unwrap().unstaged, name).clone();

    let patch = file_patch(r, &modified(), false).unwrap();
    assert_eq!(patch.hunks.len(), 2);
    // Only the second hunk.
    apply_selection(r, &patch, &[HunkSelection { hunk: 1, lines: None }], PatchAction::Stage).unwrap();
    assert_eq!(index_text(r, name), TEN.replace("\n14\n", "\nfourteen\n"));
    assert!(apply_selection(r, &patch, &[], PatchAction::Unstage).is_err());

    // One added line of the first hunk.
    let patch = file_patch(r, &modified(), false).unwrap();
    apply_selection(r, &patch, &pick(&patch, &["+extra"]), PatchAction::Stage).unwrap();
    assert_eq!(index_text(r, name), TEN.replace("\n2\n", "\n2\nextra\n").replace("\n14\n", "\nfourteen\n"));

    // Unstage just that line again.
    let staged = entry(&status(r).unwrap().staged, name).clone();
    let patch = file_patch(r, &staged, true).unwrap();
    apply_selection(r, &patch, &pick(&patch, &["+extra"]), PatchAction::Unstage).unwrap();
    assert_eq!(index_text(r, name), TEN.replace("\n14\n", "\nfourteen\n"));

    // Discard one line from the work tree.
    let patch = file_patch(r, &modified(), false).unwrap();
    apply_selection(r, &patch, &pick(&patch, &["+extra"]), PatchAction::Discard).unwrap();
    assert_eq!(get(r, name), TEN.replace("\n2\n", "\ntwo\n").replace("\n14\n", "\nfourteen\n"));
}

#[test]
fn partial_staging_edge_cases() {
    let t = Temp::new("edges");
    let r = t.0.as_path();
    init(r);
    put(r, "noeol.txt", "a");
    put(r, "gone.txt", "1\n2\n3\n");
    put(r, "ren.txt", TEN);
    commit_all(r, "base");

    // Missing newline at the end: take only the appended line.
    put(r, "noeol.txt", "a\nb");
    let c = entry(&status(r).unwrap().unstaged, "noeol.txt").clone();
    let patch = file_patch(r, &c, false).unwrap();
    apply_selection(r, &patch, &pick(&patch, &["+b"]), PatchAction::Stage).unwrap();
    assert_eq!(index_text(r, "noeol.txt"), "a\nb");
    unstage_all(r).unwrap();
    apply_selection(r, &patch, &pick(&patch, &["+b"]), PatchAction::Discard).unwrap();
    assert_eq!(get(r, "noeol.txt").trim_end(), "a");

    // Part of a new file.
    put(r, "new.txt", "x\ny\nz\n");
    let c = entry(&status(r).unwrap().unstaged, "new.txt").clone();
    let patch = file_patch(r, &c, false).unwrap();
    apply_selection(r, &patch, &pick(&patch, &["+x", "+z"]), PatchAction::Stage).unwrap();
    assert_eq!(index_text(r, "new.txt"), "x\nz\n");
    let c = entry(&status(r).unwrap().staged, "new.txt").clone();
    let patch = file_patch(r, &c, true).unwrap();
    apply_selection(r, &patch, &pick(&patch, &["+x"]), PatchAction::Unstage).unwrap();
    assert_eq!(index_text(r, "new.txt"), "z\n");

    // Part of a deletion.
    fs::remove_file(r.join("gone.txt")).unwrap();
    let c = entry(&status(r).unwrap().unstaged, "gone.txt").clone();
    let patch = file_patch(r, &c, false).unwrap();
    apply_selection(r, &patch, &pick(&patch, &["-2"]), PatchAction::Stage).unwrap();
    assert_eq!(index_text(r, "gone.txt"), "1\n3\n");

    // Unstaging a line of a renamed file keeps the rename.
    git(r, &["mv", "ren.txt", "ren2.txt"]);
    put(r, "ren2.txt", &TEN.replace("\n3\n", "\nthree\n").replace("\n12\n", "\ntwelve\n"));
    stage(r, &s(&["ren2.txt"])).unwrap();
    let c = entry(&status(r).unwrap().staged, "ren2.txt").clone();
    assert_eq!(c.kind, ChangeKind::Renamed);
    let patch = file_patch(r, &c, true).unwrap();
    apply_selection(r, &patch, &pick(&patch, &["-3", "+three"]), PatchAction::Unstage).unwrap();
    assert_eq!(index_text(r, "ren2.txt"), TEN.replace("\n12\n", "\ntwelve\n"));

    // A patch that no longer matches changes nothing.
    put(r, "noeol.txt", "q\n");
    let c = entry(&status(r).unwrap().unstaged, "noeol.txt").clone();
    let stale = file_patch(r, &c, false).unwrap();
    put(r, "noeol.txt", "something else\n");
    let all = [HunkSelection { hunk: 0, lines: None }];
    assert!(apply_selection(r, &stale, &all, PatchAction::Discard).is_err());
    assert_eq!(get(r, "noeol.txt"), "something else\n");
}

#[test]
fn partial_staging_with_crlf_conversion() {
    let t = Temp::new("crlf");
    let r = t.0.as_path();
    init(r);
    git(r, &["config", "core.autocrlf", "true"]);
    let crlf = TEN.replace('\n', "\r\n");
    put(r, "w.txt", &crlf);
    commit_all(r, "base");
    put(r, "w.txt", &crlf.replace("\n2\r\n", "\ntwo\r\n").replace("\n14\r\n", "\nfourteen\r\n"));
    let c = entry(&status(r).unwrap().unstaged, "w.txt").clone();
    let patch = file_patch(r, &c, false).unwrap();
    apply_selection(r, &patch, &[HunkSelection { hunk: 0, lines: None }], PatchAction::Stage).unwrap();
    assert_eq!(index_text(r, "w.txt"), TEN.replace("\n2\n", "\ntwo\n"));
    let patch = file_patch(r, &c, false).unwrap();
    apply_selection(r, &patch, &[HunkSelection { hunk: 0, lines: None }], PatchAction::Discard).unwrap();
    assert_eq!(get(r, "w.txt"), crlf.replace("\n2\r\n", "\ntwo\r\n"));
}

#[test]
fn history_blame_remotes_clone_undo() {
    let t = Temp::new("history");
    let (bare, r) = with_remote(&t);
    git(&r, &["mv", "f.txt", "premenovaný.txt"]);
    commit_all(&r, "rename");
    put(&r, "premenovaný.txt", "1\n2\n");
    commit_all(&r, "add line");

    let h = file_history(&r, "premenovaný.txt", 50).unwrap();
    let subjects: Vec<_> = h.iter().map(|h| h.commit.subject.as_str()).collect();
    assert_eq!(subjects, ["add line", "rename", "one"]);
    assert_eq!(h[1].change.old_path.as_deref(), Some("f.txt"));
    assert_eq!(h[2].change.path, "f.txt");

    put(&r, "premenovaný.txt", "1\n2\nuncommitted\n");
    let b = blame(&r, "premenovaný.txt", None).unwrap();
    assert_eq!(b.len(), 3);
    assert_eq!((b[0].subject.as_str(), b[0].line, b[0].text.as_str()), ("one", 1, "1"));
    assert_eq!((b[1].subject.as_str(), b[1].author.as_str()), ("add line", "Jožko Mrkvička"));
    assert!(b[1].date.split(' ').count() == 4 && b[2].date.is_empty());
    assert!(b[2].hash.chars().all(|c| c == '0'));
    assert_eq!(blame(&r, "premenovaný.txt", Some("HEAD")).unwrap().len(), 2);

    add_remote(&r, "second", "https://example.invalid/x.git").unwrap();
    git(&r, &["remote", "set-url", "--push", "second", "ssh://example.invalid/y.git"]);
    let list = remote_list(&r).unwrap();
    assert_eq!(list.len(), 2);
    assert_eq!(list[1].fetch_url, "https://example.invalid/x.git");
    assert_eq!(list[1].push_url, "ssh://example.invalid/y.git");
    rename_remote(&r, "second", "third").unwrap();
    set_remote_url(&r, "third", "https://example.invalid/z.git").unwrap();
    remove_remote(&r, "third").unwrap();
    assert_eq!(remote_list(&r).unwrap().len(), 1);

    let dest = t.0.join("klon č. 2");
    clone_repo(bare.to_str().unwrap(), &dest, false).unwrap();
    assert!(is_repo(&dest) && dest.join("f.txt").exists());
    assert!(clone_repo("--upload-pack=x", &t.0.join("no"), false).is_err());
    let fresh = t.0.join("fresh/nested");
    init_repo(&fresh).unwrap();
    assert!(is_repo(&fresh));

    git(&r, &["checkout", "-q", "premenovaný.txt"]);
    assert_eq!(undo_last_commit(&r).unwrap(), "add line");
    assert_eq!(status(&r).unwrap().staged.len(), 1);
    configure(&fresh);
    put(&fresh, "a", "a");
    commit_all(&fresh, "root");
    assert_eq!(undo_last_commit(&fresh).unwrap(), "root");
    let st = status(&fresh).unwrap();
    assert_eq!((st.head.as_str(), st.staged.len()), ("", 1));

    push_tags(&r, "origin").unwrap();
    commit(&r, "again", false).unwrap();
    push(&r).unwrap();
    git(&r, &["commit", "-q", "--amend", "-m", "rewritten"]);
    assert!(push(&r).is_err());
    push_force_with_lease(&r).unwrap();
    pull_rebase(&r).unwrap();
}

fn step(c: &RebaseCommit, action: RebaseAction) -> RebaseStep {
    RebaseStep { hash: c.hash.clone(), action }
}

fn subjects(r: &Path) -> Vec<String> {
    git(r, &["log", "--format=%s"]).lines().map(str::to_string).collect()
}

#[test]
fn interactive_rebase() {
    use RebaseAction::*;
    let t = Temp::new("irebase & space");
    let (_bare, r) = with_remote(&t);
    let base = head(&r);
    for n in ["a", "b", "c", "d", "e"] {
        put(&r, &format!("{n}.txt"), n);
        commit_all(&r, &format!("add {n}"));
        if n == "a" {
            push(&r).unwrap();
        }
    }
    let list = rebase_commits(&r, &base).unwrap();
    assert_eq!(list.iter().map(|c| c.subject.as_str()).collect::<Vec<_>>(), ["add a", "add b", "add c", "add d", "add e"]);
    assert!(list[0].pushed && !list[1].pushed);
    let [a, b, c, d, e] = [0, 1, 2, 3, 4].map(|i| &list[i]);

    // Invalid plans change nothing.
    let before = head(&r);
    assert!(rebase_interactive(&r, &base, &[step(a, Pick)], false).is_err());
    let squash_first = [step(a, Fixup), step(b, Pick), step(c, Pick), step(d, Pick), step(e, Pick)];
    assert!(rebase_interactive(&r, &base, &squash_first, false).is_err());
    put(&r, "a.txt", "dirty");
    let plan = [
        step(b, Reword("Nové b: \"úvodzovky\" & $x\n\n# telo".into())),
        step(a, Pick),
        step(d, Squash(Some("a+d spolu".into()))),
        step(c, Drop),
        step(e, Pick),
    ];
    assert!(rebase_interactive(&r, &base, &plan, false).unwrap_err().contains("uncommitted"));
    assert_eq!(head(&r), before);

    assert_eq!(rebase_interactive(&r, &base, &plan, true).unwrap(), RebaseOutcome::Completed);
    assert_eq!(subjects(&r), ["add e", "a+d spolu", "Nové b: \"úvodzovky\" & $x", "one"]);
    assert_eq!(commit_message(&r, "HEAD~2").unwrap(), "Nové b: \"úvodzovky\" & $x\n\n# telo");
    assert!(r.join("d.txt").exists() && !r.join("c.txt").exists());
    assert_eq!(get(&r, "a.txt"), "dirty", "autostash restored");
    git(&r, &["checkout", "-q", "a.txt"]);

    // Default squash message keeps both; fixup keeps the first.
    let list = rebase_commits(&r, &base).unwrap();
    let plan = [step(&list[0], Pick), step(&list[1], Squash(None)), step(&list[2], Fixup)];
    assert_eq!(rebase_interactive(&r, &base, &plan, false).unwrap(), RebaseOutcome::Completed);
    let message = commit_message(&r, "HEAD").unwrap();
    assert!(message.contains("Nové b") && message.contains("a+d spolu") && !message.contains("add e"), "{message}");
    assert_eq!(subjects(&r).len(), 2);

    // Including the very first commit.
    let list = rebase_commits(&r, "").unwrap();
    let plan = [step(&list[0], Reword("root renamed".into())), step(&list[1], Pick)];
    assert_eq!(rebase_interactive(&r, "", &plan, false).unwrap(), RebaseOutcome::Completed);
    assert_eq!(subjects(&r)[1], "root renamed");

    create_branch(&r, "side", "").unwrap();
    put(&r, "s", "s");
    commit_all(&r, "s");
    checkout(&r, "main").unwrap();
    let before_merge = head(&r);
    merge_with(&r, "side", &MergeOptions { mode: MergeMode::NoFastForward, ..Default::default() }).unwrap();
    assert!(rebase_commits(&r, &before_merge).unwrap_err().contains("merge"));
}

#[test]
fn interactive_rebase_conflicts_continue_skip_abort() {
    use RebaseAction::*;
    let t = Temp::new("irebase conflict");
    let r = t.0.as_path();
    init(r);
    put(r, "f", "0\n");
    commit_all(r, "base");
    let base = head(r);
    for n in ["1", "2"] {
        put(r, "f", &format!("{n}\n"));
        commit_all(r, &format!("set {n}"));
    }
    let list = rebase_commits(r, &base).unwrap();
    let swapped = [
        step(&list[1], Reword("two reworded".into())),
        step(&list[0], Reword("one reworded".into())),
    ];
    let start = head(r);
    let outcome = rebase_interactive(r, &base, &swapped, false).unwrap();
    assert_eq!(outcome, RebaseOutcome::Conflicts(vec!["f".into()]));
    assert_eq!(operation_state(r).unwrap().kind, "rebase");
    abort_operation(r).unwrap();
    assert_eq!(head(r), start);

    // Resolve both stops; the new messages survive "continue".
    rebase_interactive(r, &base, &swapped, false).unwrap();
    resolve_with_text(r, "f", "2\n").unwrap();
    assert!(continue_operation(r).is_err(), "stops again at the next commit");
    resolve_with_text(r, "f", "1\n").unwrap();
    continue_operation(r).unwrap();
    assert_eq!(operation_in_progress(r), None);
    assert_eq!(subjects(r), ["one reworded", "two reworded", "base"]);

    // Skipping a reworded commit must not rename the one before it.
    reset(r, &start, ResetMode::Hard).unwrap();
    rebase_interactive(r, &base, &swapped, false).unwrap();
    skip_operation(r).unwrap_or_default();
    if operation_in_progress(r).is_some() {
        resolve_with_text(r, "f", "1\n").unwrap();
        continue_operation(r).unwrap();
    }
    assert_eq!(subjects(r), ["one reworded", "base"]);
}

#[test]
fn reflog_and_restore() {
    let t = Temp::new("reflog");
    let r = t.0.as_path();
    init(r);
    assert!(reflog(r, "HEAD", 10).unwrap().is_empty());
    put(r, "f", "1\n");
    commit_all(r, "first");
    put(r, "f", "2\n");
    commit_all(r, "second");
    let second = head(r);
    reset(r, "HEAD~1", ResetMode::Hard).unwrap();
    let log = reflog(r, "HEAD", 10).unwrap();
    assert_eq!((log[0].selector.as_str(), log[0].action.as_str()), ("HEAD@{0}", "reset"));
    assert_eq!((log[1].hash.as_str(), log[1].subject.as_str()), (second.as_str(), "second"));
    assert_eq!(log[1].message, "second");
    assert!(log[0].date.split(' ').count() == 4, "{}", log[0].date);
    assert_eq!(reflog(r, "main", 2).unwrap().len(), 2);

    put(r, "untracked", "u");
    reset_keep(r, &log[1].hash).unwrap();
    assert_eq!(head(r), second);
    put(r, "f", "dirty\n");
    assert!(reset_keep(r, "HEAD~1").is_err());
    assert_eq!(get(r, "f"), "dirty\n");
}

#[test]
fn contents_for_side_by_side() {
    let t = Temp::new("contents");
    let r = t.0.as_path();
    init(r);
    put(r, "á.txt", "1\n");
    commit_all(r, "one");
    put(r, "á.txt", "2\n");
    stage_all(r).unwrap();
    put(r, "á.txt", "3\n");
    put(r, "n", "n\n");
    let st = status(r).unwrap();
    let get_both = |c: &FileChange, s: DiffSource| {
        let x = file_contents(r, c, &s).unwrap();
        let text = |v: Option<Vec<u8>>| v.map(|v| String::from_utf8(v).unwrap());
        (text(x.old), text(x.new))
    };
    let some = |s: &str| Some(s.to_string());
    let c = entry(&st.unstaged, "á.txt");
    assert_eq!(get_both(c, DiffSource::WorkTree), (some("2\n"), some("3\n")));
    assert_eq!(get_both(c, DiffSource::Staged), (some("1\n"), some("2\n")));
    assert_eq!(get_both(entry(&st.unstaged, "n"), DiffSource::WorkTree), (None, some("n\n")));
    assert_eq!(get_both(c, DiffSource::Commit(head(r))), (None, some("1\n")));
    assert_eq!(get_both(c, DiffSource::Range("HEAD".into(), "HEAD".into())), (some("1\n"), some("1\n")));
    let parsed = parse_diff(&diff_file(r, c, false).unwrap());
    assert_eq!(parsed.hunks[0].lines.len(), 2);
}

#[test]
fn bulk_fetch_and_ff_only_pull() {
    let t = Temp::new("bulk");
    let (bare, a) = with_remote(&t);
    let clone = |name: &str| {
        let dir = t.0.join(name);
        clone_repo(bare.to_str().unwrap(), &dir, false).unwrap();
        configure(&dir);
        // The clone was checked out with the machine's line ending settings.
        put(&dir, "f.txt", "1\n");
        stage(&dir, &s(&["f.txt"])).unwrap();
        dir
    };
    let behind = clone("behind");
    let diverged = clone("diverged");
    let dirty = clone("dirty");
    let lonely = t.0.join("lonely");
    init(&lonely);
    put(&lonely, "x", "x");
    commit_all(&lonely, "x");

    put(&a, "f.txt", "new\n");
    commit_all(&a, "remote change");
    push(&a).unwrap();
    put(&diverged, "mine", "m");
    commit_all(&diverged, "mine");
    put(&dirty, "f.txt", "uncommitted\n");

    let repos = vec![behind.clone(), diverged.clone(), dirty.clone(), lonely.clone(), a.clone()];
    let results = std::sync::Mutex::new(Vec::new());
    bulk(&repos, BulkOp::Fetch, |r| results.lock().unwrap().push(r));
    assert!(results.lock().unwrap().iter().all(|r| r.outcome == Ok(None)));
    results.lock().unwrap().clear();
    bulk(&repos, BulkOp::PullFfOnly, |r| results.lock().unwrap().push(r));
    let results = results.into_inner().unwrap();
    let of = |p: &PathBuf| results.iter().find(|r| &r.repo == p).unwrap().outcome.clone();
    assert_eq!(of(&behind), Ok(Some(PullOutcome::Updated(1))));
    assert_eq!(of(&diverged), Ok(Some(PullOutcome::Diverged { ahead: 1, behind: 1 })));
    assert!(of(&dirty).is_err());
    assert_eq!(get(&dirty, "f.txt"), "uncommitted\n");
    assert_eq!(of(&lonely), Ok(Some(PullOutcome::NoUpstream)));
    assert_eq!(of(&a), Ok(Some(PullOutcome::UpToDate)));
}

#[test]
fn pull_non_current_branch() {
    let t = Temp::new("pull-branch");
    let (bare, a) = with_remote(&t);
    let b = t.0.join("b");
    clone_repo(bare.to_str().unwrap(), &b, false).unwrap();
    configure(&b);

    // Push a new commit from `a` to `origin/main`.
    put(&a, "f.txt", "two\n");
    commit_all(&a, "two");
    push(&a).unwrap();

    // In `b`, switch away from `main` onto `side` with uncommitted changes.
    create_branch(&b, "side", "").unwrap();
    put(&b, "side.txt", "dirty\n");

    // Fast-forwarding non-current `main` succeeds without touching `side` or its dirty file.
    let msg = pull_branch(&b, "main").unwrap();
    assert!(msg.contains("1 commit"), "{msg}");
    assert_eq!(status(&b).unwrap().branch, "side");
    assert_eq!(get(&b, "side.txt"), "dirty\n");
    let details = branch_details(&b).unwrap();
    let main_info = details.iter().find(|x| x.name == "main").unwrap();
    assert_eq!((main_info.ahead, main_info.behind), (0, 0));

    // Current branch is rejected.
    assert!(pull_branch(&b, "side").is_err());

    // Diverged non-current branch is rejected.
    create_branch(&b, "div", "HEAD~0").unwrap();
    set_upstream(&b, "div", "origin/main").unwrap();
    put(&b, "div.txt", "local\n");
    commit_all(&b, "local commit");
    checkout(&b, "side").unwrap();
    assert!(pull_branch(&b, "div").is_err());
}

#[test]
fn stash_staged_unstaged_and_snapshot() {
    let t = Temp::new("stash-modes");
    let r = t.0.as_path();
    init(r);
    put(r, "a.txt", "a\n");
    put(r, "b.txt", "b\n");
    put(r, "c.txt", "c\n");
    commit_all(r, "base");

    // a: staged only, b: unstaged only, c: both.
    put(r, "a.txt", "a2\n");
    put(r, "c.txt", "c2\n");
    stage(r, &s(&["a.txt", "c.txt"])).unwrap();
    put(r, "b.txt", "b2\n");
    put(r, "c.txt", "c3\n");

    // Staged only (clean files): c, which also has unstaged edits, stays.
    let staged = StashOptions { paths: s(&["a.txt"]), ..Default::default() };
    stash_save(r, &staged).unwrap().unwrap();
    assert_eq!(get(r, "a.txt"), "a\n");
    assert_eq!(get(r, "b.txt"), "b2\n");
    assert_eq!(get(r, "c.txt"), "c3\n");
    stash_pop_hash(r, &stashes(r).unwrap()[0].hash).unwrap();
    stage(r, &s(&["a.txt"])).unwrap();

    // Unstaged only (everything): the index stays, the worktree is reset to it.
    let unstaged = StashOptions { keep_index: true, ..Default::default() };
    stash_save(r, &unstaged).unwrap().unwrap();
    assert_eq!(get(r, "b.txt"), "b\n");
    assert_eq!(get(r, "a.txt"), "a2\n", "staged-only file untouched");
    assert_eq!(get(r, "c.txt"), "c2\n", "index version of c kept");

    // Snapshot: stash exists and the working tree is unchanged.
    put(r, "b.txt", "b4\n");
    let snap = StashOptions { keep_working_tree: true, paths: s(&["b.txt"]), ..Default::default() };
    stash_save(r, &snap).unwrap().unwrap();
    assert_eq!(get(r, "b.txt"), "b4\n");
    assert_eq!(stashes(r).unwrap().len(), 2);
}
