//! Unfinished work in a repository.
use super::*;

#[test]
fn work_summary_lists_unfinished_branches() {
    let t = Temp::new("work");
    let bare = t.0.join("origin.git");
    let a = t.0.join("a");
    fs::create_dir_all(&bare).unwrap();
    git(&bare, &["init", "-q", "--bare", "-b", "main"]);
    init(&a);
    // No remote at all: nothing to publish to.
    put(&a, "f.txt", "1\n");
    commit_all(&a, "one");
    let none = work_summary(&a).unwrap();
    assert!(none.branches.is_empty() && none.stashes == 0);

    git(&a, &["remote", "add", "origin", bare.to_str().unwrap()]);
    push(&a).unwrap();
    assert!(work_summary(&a).unwrap().branches.is_empty());

    put(&a, "f.txt", "2\n");
    commit_all(&a, "local only");
    // Published, then merged: not unfinished. Never published with work: unfinished.
    git(&a, &["branch", "merged-away"]);
    create_branch(&a, "idea", "HEAD").unwrap();
    put(&a, "g.txt", "g\n");
    commit_all(&a, "idea work");
    checkout(&a, "main").unwrap();
    put(&a, "h.txt", "h\n");
    stash_save(&a, &StashOptions { include_untracked: true, ..Default::default() }).unwrap();

    let w = work_summary(&a).unwrap();
    assert_eq!(w.stashes, 1);
    let find = |name: &str| w.branches.iter().find(|b| b.name == name);
    assert_eq!(find("main").unwrap().kind, Unfinished::Unpushed(1));
    assert_eq!(find("idea").unwrap().kind, Unfinished::NoUpstream);
    assert!(find("merged-away").is_none());
    assert_eq!(w.branches.len(), 2);
}
