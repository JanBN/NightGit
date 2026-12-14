//! Integration tests against throwaway repositories in the temp folder.
//! Set NIGHTGIT_TEST_DIR to choose where they are created.
mod pro;
mod search;
mod work;

use super::*;
use std::fs;
use std::sync::atomic::{AtomicUsize, Ordering};

struct Temp(PathBuf);

impl Temp {
    fn new(name: &str) -> Self {
        static N: AtomicUsize = AtomicUsize::new(0);
        let base = std::env::var_os("NIGHTGIT_TEST_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        // Spaces, '&' and Czech/Slovak letters on purpose.
        let dir = base.join(format!(
            "rg test & žluťoučký {name} {} {}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Temp(dir)
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        // git objects are read-only; clear that before deleting.
        fn writable(dir: &Path) {
            for e in fs::read_dir(dir).into_iter().flatten().flatten() {
                if e.file_type().is_ok_and(|t| t.is_dir()) {
                    writable(&e.path());
                } else if let Ok(m) = e.metadata() {
                    let mut p = m.permissions();
                    p.set_readonly(false);
                    let _ = fs::set_permissions(e.path(), p);
                }
            }
        }
        writable(&self.0);
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn git(repo: &Path, args: &[&str]) -> String {
    write(repo, args).run().unwrap_or_else(|e| panic!("git {args:?}: {e}")).text()
}

fn configure(repo: &Path) {
    for (k, v) in [
        ("user.name", "Jožko Mrkvička"),
        ("user.email", "jozko@example.com"),
        ("core.autocrlf", "false"),
        ("commit.gpgsign", "false"),
        ("tag.gpgsign", "false"),
        ("core.hooksPath", "no-hooks"),
    ] {
        git(repo, &["config", k, v]);
    }
}

fn init(dir: &Path) {
    fs::create_dir_all(dir).unwrap();
    git(dir, &["init", "-q", "-b", "main"]);
    configure(dir);
}

fn put(repo: &Path, path: &str, text: &str) {
    let full = repo.join(path);
    fs::create_dir_all(full.parent().unwrap()).unwrap();
    fs::write(full, text).unwrap();
}

fn get(repo: &Path, path: &str) -> String {
    fs::read_to_string(repo.join(path)).unwrap()
}

fn s(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

fn entry<'a>(list: &'a [FileChange], path: &str) -> &'a FileChange {
    list.iter().find(|c| c.path == path).unwrap_or_else(|| panic!("{path} not in {list:?}"))
}

fn commit_all(repo: &Path, message: &str) {
    stage_all(repo).unwrap();
    commit(repo, message, false).unwrap();
}

const CZ: &str = "složka s mezerou/příliš žluťoučký kůň.txt";

#[test]
fn unset_config_key_is_not_a_logged_failure() {
    let t = Temp::new("unset-config");
    let r = t.0.as_path();
    init(r);
    let failed = |args: &[&str]| {
        assert_ne!(read(r, args).output().unwrap().code, 0);
        let log = command_log();
        let last = log.iter().rev().find(|e| e.repo_path == r).unwrap();
        last.error.is_some()
    };
    assert!(!failed(&["config", "--get", "nightgit.unset"]));
    assert!(!failed(&["config", "--path", "--get", "nightgit.unset"]));
    // A malformed key also exits 1, but git says why.
    assert!(failed(&["config", "--get", "nosection"]));
    assert!(failed(&["rev-parse", "--verify", "no-such-ref"]));
}

#[test]
fn empty_repo() {
    let t = Temp::new("empty");
    let r = t.0.as_path();
    init(r);
    let st = status(r).unwrap();
    assert_eq!((st.branch.as_str(), st.head.as_str(), st.detached), ("main", "", false));
    assert!(log(r, &LogOptions::default()).unwrap().is_empty());
    assert!(branches(r).unwrap().is_empty());
    unstage_all(r).unwrap();

    put(r, CZ, "a\n");
    put(r, "b.txt", "b\n");
    stage(r, &s(&[CZ, "b.txt"])).unwrap();
    assert_eq!(status(r).unwrap().staged.len(), 2);
    unstage(r, &s(&[CZ])).unwrap();
    let st = status(r).unwrap();
    assert_eq!(st.staged.len(), 1);
    assert_eq!(entry(&st.unstaged, CZ).kind, ChangeKind::Untracked);
    unstage_all(r).unwrap();
    assert!(status(r).unwrap().staged.is_empty());

    // Discard a staged-only addition before the first commit.
    stage(r, &s(&["b.txt"])).unwrap();
    let st = status(r).unwrap();
    discard(r, &[entry(&st.staged, "b.txt").clone()]).unwrap();
    assert!(!r.join("b.txt").exists());
}

#[test]
fn status_stage_commit_diff() {
    let t = Temp::new("commit");
    let r = t.0.as_path();
    init(r);
    put(r, CZ, "one\n");
    put(r, "ren.txt", "line 1\nline 2\nline 3\nline 4\n");
    put(r, "[x].txt", "brackets\n");
    put(r, "x.txt", "plain x\n");

    let st = status(r).unwrap();
    assert_eq!(st.unstaged.len(), 4);
    let d = diff_file(r, entry(&st.unstaged, CZ), false).unwrap();
    assert!(d.contains("+one") && d.contains("new file") && d.contains("kůň"), "{d}");

    // Literal pathspecs: "[x].txt" must not also match "x.txt".
    stage(r, &s(&["[x].txt"])).unwrap();
    let st = status(r).unwrap();
    assert_eq!(st.staged.len(), 1);
    assert_eq!(st.staged[0].path, "[x].txt");

    stage(r, &[]).unwrap();
    assert_eq!(status(r).unwrap().staged.len(), 1);
    commit_all(r, "První commit\n\n# not a comment\nbody");
    let st = status(r).unwrap();
    assert_eq!(st.change_count(), 0);
    assert_eq!(st.head.len(), 40);

    git(r, &["mv", "ren.txt", "renamed ü.txt"]);
    put(r, CZ, "one\ntwo\n");
    let st = status(r).unwrap();
    let ren = entry(&st.staged, "renamed ü.txt");
    assert_eq!((ren.kind, ren.old_path.as_deref()), (ChangeKind::Renamed, Some("ren.txt")));
    assert!(diff_file(r, ren, true).unwrap().contains("rename from ren.txt"));
    assert!(diff_file(r, entry(&st.unstaged, CZ), false).unwrap().contains("+two"));

    // Unstaging the new name also unstages the removal of the old one.
    unstage(r, &s(&["renamed ü.txt"])).unwrap();
    assert!(status(r).unwrap().staged.is_empty());
    commit_all(r, "second");

    let all = log(r, &LogOptions::default()).unwrap();
    assert_eq!(all.len(), 2);
    let top = &all[0];
    assert_eq!(top.subject, "second");
    assert_eq!(top.author, "Jožko Mrkvička");
    assert_eq!(top.email, "jozko@example.com");
    assert_eq!(top.parents, [all[1].hash.clone()]);
    assert_eq!(top.refs, [GitRef { name: "main".into(), kind: RefKind::Head }]);
    assert!(top.timestamp > 1_600_000_000);
    let parts: Vec<_> = top.date.split(' ').collect();
    assert!(parts.len() == 4 && !parts[0].starts_with('0') && parts[3].len() == 5, "{}", top.date);

    let files = commit_files(r, &top.hash).unwrap();
    assert_eq!(files.len(), 2);
    assert_eq!(entry(&files, "renamed ü.txt").old_path.as_deref(), Some("ren.txt"));
    assert!(commit_diff(r, &top.hash, "renamed ü.txt").unwrap().contains("rename from"));
    assert!(commit_diff(r, &top.hash, CZ).unwrap().contains("+two"));
    // Root commit.
    assert_eq!(commit_files(r, &all[1].hash).unwrap().len(), 4);
    assert_eq!(commit_message(r, &all[1].hash).unwrap(), "První commit\n\n# not a comment\nbody");

    commit(r, "", true).unwrap();
    assert_eq!(log(r, &LogOptions::default()).unwrap()[0].subject, "second");
    commit(r, "amended", true).unwrap();
    let l = log(r, &LogOptions::default()).unwrap();
    assert_eq!((l.len(), l[0].subject.as_str()), (2, "amended"));

    let by = |a: &str| LogOptions { author: Some(a.into()), ..Default::default() };
    assert_eq!(log(r, &by("Mrkvič")).unwrap().len(), 2);
    assert_eq!(log(r, &by("JOZKO@")).unwrap().len(), 2);
    assert_eq!(log(r, &by("nobody")).unwrap().len(), 0);
    let one = LogOptions { max_count: 1, ..Default::default() };
    assert_eq!(log(r, &one).unwrap().len(), 1);

    assert!(commit(r, "nothing", false).is_err());
}

#[test]
fn amend_loads_and_unstages_commit_files() {
    let t = Temp::new("amend-unstage");
    let r = t.0.as_path();
    init(r);

    // Root commit: two files; unstage one and amend.
    put(r, "a.txt", "a1\n");
    put(r, "b.txt", "b1\n");
    stage_all(r).unwrap();
    commit(r, "root", false).unwrap();

    let staged = amend_staged_files(r).unwrap();
    assert_eq!(staged.len(), 2);
    unstage_amend(r, &s(&["b.txt"])).unwrap();
    let staged = amend_staged_files(r).unwrap();
    assert_eq!(staged.len(), 1);
    assert_eq!(staged[0].path, "a.txt");
    commit(r, "root amended", true).unwrap();
    assert_eq!(commit_files(r, "HEAD").unwrap().len(), 1);
    assert_eq!(entry(&status(r).unwrap().unstaged, "b.txt").kind, ChangeKind::Untracked);

    // Second commit: modify a.txt, add b.txt and c.txt.
    put(r, "a.txt", "a2\n");
    put(r, "c.txt", "c1\n");
    stage_all(r).unwrap();
    commit(r, "second", false).unwrap();
    assert!(status(r).unwrap().staged.is_empty());

    let staged = amend_staged_files(r).unwrap();
    assert_eq!(staged.len(), 3);
    let mod_a = entry(&staged, "a.txt");
    assert!(diff_file_amend_opts(r, mod_a, true, true, false).unwrap().contains("+a2"));

    // Unstage modified a.txt and added c.txt, leaving only b.txt in the amended commit.
    unstage_amend(r, &s(&["a.txt", "c.txt"])).unwrap();
    let staged = amend_staged_files(r).unwrap();
    assert_eq!(staged.len(), 1);
    assert_eq!(staged[0].path, "b.txt");
    let st = status(r).unwrap();
    assert_eq!(entry(&st.unstaged, "a.txt").kind, ChangeKind::Modified);
    assert_eq!(entry(&st.unstaged, "c.txt").kind, ChangeKind::Untracked);

    commit(r, "second amended", true).unwrap();
    let files = commit_files(r, "HEAD").unwrap();
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].path, "b.txt");
    let st = status(r).unwrap();
    assert!(st.staged.is_empty());
    assert_eq!(st.unstaged.len(), 2);
}

#[test]
fn discard_all_kinds() {
    let t = Temp::new("discard");
    let r = t.0.as_path();
    init(r);
    put(r, "mod.txt", "orig\n");
    put(r, "del.txt", "del\n");
    put(r, "ren.txt", "rename me please\n");
    put(r, "both.txt", "v1\n");
    put(r, "keep.txt", "keep\n");
    commit_all(r, "base");

    put(r, "mod.txt", "changed\n");
    fs::remove_file(r.join("del.txt")).unwrap();
    git(r, &["mv", "ren.txt", "ren2.txt"]);
    put(r, "both.txt", "v2\n");
    stage(r, &s(&["both.txt"])).unwrap();
    put(r, "both.txt", "v3\n");
    put(r, "new dir/deep/ünew.txt", "u\n");
    put(r, "added.txt", "a\n");
    stage(r, &s(&["added.txt"])).unwrap();

    let st = status(r).unwrap();
    discard(r, &st.unstaged).unwrap();
    assert_eq!(get(r, "mod.txt"), "orig\n");
    assert_eq!(get(r, "del.txt"), "del\n");
    assert_eq!(get(r, "both.txt"), "v2\n", "staged part must survive");
    assert!(!r.join("new dir").exists());

    let st = status(r).unwrap();
    assert!(st.unstaged.is_empty(), "{:?}", st.unstaged);
    discard(r, &st.staged).unwrap();
    assert_eq!(status(r).unwrap().change_count(), 0);
    assert_eq!(get(r, "ren.txt"), "rename me please\n");
    assert!(!r.join("ren2.txt").exists() && !r.join("added.txt").exists());
    assert_eq!(get(r, "both.txt"), "v1\n");

    // Case-only rename.
    git(r, &["mv", "keep.txt", "KEEP.txt"]);
    discard(r, &status(r).unwrap().staged).unwrap();
    assert_eq!(status(r).unwrap().change_count(), 0);
    assert_eq!(get(r, "keep.txt"), "keep\n");

    // A nested repository is never deleted.
    init(&r.join("inner"));
    put(r, "inner/file", "x");
    let st = status(r).unwrap();
    assert!(discard(r, &st.unstaged).is_err());
    assert!(r.join("inner/file").exists());
}

#[test]
fn discard_submodule_changes() {
    let t = Temp::new("discard_sub");
    let sub_src = t.0.join("sub_src");
    let r = t.0.join("main");
    init(&sub_src);
    put(&sub_src, "a.txt", "v1\n");
    commit_all(&sub_src, "sub init");

    init(&r);
    put(&r, "root.txt", "root\n");
    commit_all(&r, "root");
    git(
        &r,
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            sub_src.to_str().unwrap(),
            "Submodules/common",
        ],
    );
    commit_all(&r, "add submodule");

    let sub = r.join("Submodules/common");

    // 1. Dirty tracked + untracked file inside submodule.
    put(&sub, "a.txt", "dirty\n");
    put(&sub, "extra.txt", "untracked\n");
    let st = status(&r).unwrap();
    assert!(st.submodules.contains("Submodules/common"));
    assert_eq!(st.unstaged.len(), 1);
    discard(&r, &st.unstaged).unwrap();
    let st = status(&r).unwrap();
    assert_eq!(st.change_count(), 0);
    assert!(!sub.join("extra.txt").exists());
    assert_eq!(fs::read_to_string(sub.join("a.txt")).unwrap().trim(), "v1");

    // 2. New commit checked out inside submodule (unstaged).
    put(&sub, "a.txt", "v2\n");
    commit_all(&sub, "sub v2");
    let st = status(&r).unwrap();
    assert_eq!(st.unstaged.len(), 1);
    discard(&r, &st.unstaged).unwrap();
    let st = status(&r).unwrap();
    assert_eq!(st.change_count(), 0);
    assert_eq!(fs::read_to_string(sub.join("a.txt")).unwrap().trim(), "v1");

    // 3. Staged submodule commit.
    put(&sub, "a.txt", "v3\n");
    commit_all(&sub, "sub v3");
    stage(&r, &[String::from("Submodules/common")]).unwrap();
    let st = status(&r).unwrap();
    assert_eq!(st.staged.len(), 1);
    discard(&r, &st.staged).unwrap();
    let st = status(&r).unwrap();
    assert_eq!(st.change_count(), 0);
    assert_eq!(fs::read_to_string(sub.join("a.txt")).unwrap().trim(), "v1");
}

#[test]
fn many_paths() {
    let t = Temp::new("many");
    let r = t.0.as_path();
    init(r);
    put(r, "seed", "x");
    commit_all(r, "seed");
    // ~45 kB of paths, past the 32k command line limit.
    let paths: Vec<String> = (0..600)
        .map(|i| format!("long folder name with spaces/file number {i:05} with a long name.txt"))
        .collect();
    for p in &paths {
        put(r, p, "x\n");
    }
    stage(r, &paths).unwrap();
    assert_eq!(status(r).unwrap().staged.len(), 600);
    unstage(r, &paths).unwrap();
    assert_eq!(status(r).unwrap().unstaged.len(), 600);
    stage(r, &paths).unwrap();
    discard(r, &status(r).unwrap().staged).unwrap();
    assert_eq!(status(r).unwrap().change_count(), 0);
}

#[test]
fn branches_remote_push_pull_stash() {
    let t = Temp::new("remote");
    let bare = t.0.join("origin repo.git");
    let a = t.0.join("klon A");
    let b = t.0.join("klon B");
    fs::create_dir_all(&bare).unwrap();
    git(&bare, &["init", "-q", "--bare", "-b", "main"]);
    init(&a);
    put(&a, "f.txt", "1\n");
    commit_all(&a, "one");
    assert!(push(&a).unwrap_err().contains("no remote"));
    git(&a, &["remote", "add", "origin", bare.to_str().unwrap()]);
    push(&a).unwrap();
    assert_eq!(status(&a).unwrap().upstream.as_deref(), Some("origin/main"));

    git(&t.0, &["clone", "-q", bare.to_str().unwrap(), b.to_str().unwrap()]);
    configure(&b);

    create_branch(&a, "feature/nový", "HEAD").unwrap();
    assert_eq!(status(&a).unwrap().branch, "feature/nový");
    put(&a, "g.txt", "g\n");
    commit_all(&a, "feature work");
    git(&a, &["tag", "v1"]);
    push(&a).unwrap();
    assert_eq!(status(&a).unwrap().upstream.as_deref(), Some("origin/feature/nový"));

    fetch(&b).unwrap();
    git(&b, &["fetch", "-q", "--tags"]);
    let br = branches(&b).unwrap();
    assert!(br.iter().any(|x| x.name == "origin/feature/nový" && x.is_remote));
    assert!(br.iter().any(|x| x.name == "main" && x.is_current && !x.is_remote));
    assert!(!br.iter().any(|x| x.name.ends_with("HEAD")));

    checkout(&b, "origin/feature/nový").unwrap();
    let st = status(&b).unwrap();
    assert_eq!(st.branch, "feature/nový");
    assert_eq!(st.upstream.as_deref(), Some("origin/feature/nový"));
    checkout(&b, "main").unwrap();
    checkout(&b, "origin/feature/nový").unwrap();
    assert_eq!(status(&b).unwrap().branch, "feature/nový");
    git(&b, &["tag", "-f", "v1"]);
    checkout(&b, "v1").unwrap();
    let st = status(&b).unwrap();
    assert!(st.detached && st.branch.len() == 7);
    assert!(push(&b).unwrap_err().contains("detached"));
    let l = log(&b, &LogOptions::default()).unwrap();
    assert!(l[0].refs.iter().any(|r| r.kind == RefKind::Head && r.name == "HEAD"));
    assert!(l[0].refs.iter().any(|r| r.kind == RefKind::Tag && r.name == "v1"));
    assert!(l[0].refs.iter().any(|r| r.kind == RefKind::RemoteBranch));
    let local = log(&b, &LogOptions { include_remotes: false, ..Default::default() }).unwrap();
    assert!(local.iter().all(|c| c.refs.iter().all(|r| r.kind != RefKind::RemoteBranch)));
    let only_main = LogOptions { branch: Some("main".into()), ..Default::default() };
    assert_eq!(log(&b, &only_main).unwrap().len(), 1);
    let only_head = LogOptions {
        current_branch: true,
        branch: Some("nonexistent".into()),
        ..Default::default()
    };
    assert_eq!(log(&b, &only_head).unwrap().len(), 2);

    // A new branch started from origin/main must push under its own name.
    create_branch(&b, "other", "origin/main").unwrap();
    assert_eq!(status(&b).unwrap().upstream, None);
    git(&b, &["branch", "--set-upstream-to=origin/main"]);
    push(&b).unwrap();
    assert_eq!(status(&b).unwrap().upstream.as_deref(), Some("origin/other"));

    // Diverge main, then pull (merge) and push.
    checkout(&b, "main").unwrap();
    checkout(&a, "main").unwrap();
    put(&a, "from-a.txt", "a\n");
    commit_all(&a, "from a");
    push(&a).unwrap();
    put(&b, "from-b.txt", "b\n");
    commit_all(&b, "from b");
    assert!(push(&b).is_err());
    fetch(&b).unwrap();
    let st = status(&b).unwrap();
    assert_eq!((st.ahead, st.behind), (1, 1));
    pull(&b).unwrap();
    assert!(b.join("from-a.txt").exists());
    push(&b).unwrap();
    assert_eq!(status(&b).unwrap().ahead, 0);

    // A merge commit shows what it brought in.
    let head = status(&b).unwrap().head;
    assert_eq!(commit_files(&b, &head).unwrap()[0].path, "from-a.txt");
    assert!(commit_diff(&b, &head, "from-a.txt").unwrap().contains("+a"));

    // Stash keeps the staged / unstaged split.
    put(&b, "f.txt", "staged\n");
    stage_all(&b).unwrap();
    put(&b, "untracked.txt", "u\n");
    stash_push(&b).unwrap();
    assert_eq!(status(&b).unwrap().change_count(), 0);
    let l = log(&b, &LogOptions::default()).unwrap();
    let stash = l.iter().find(|c| c.refs.iter().any(|r| r.kind == RefKind::Stash)).unwrap();
    assert_eq!(stash.parents.len(), 1);
    assert!(!l.iter().any(|c| c.subject.starts_with("index on")
        || c.subject.starts_with("untracked files on")));
    stash_pop(&b).unwrap();
    let st = status(&b).unwrap();
    assert_eq!((st.staged.len(), st.unstaged.len()), (1, 1));
    assert!(stash_pop(&b).is_err());
}

#[test]
fn current_branch_log_shows_stash() {
    let t = Temp::new("current-branch-stash");
    let r = t.0.as_path();
    init(r);
    put(r, "a.txt", "base\n");
    commit_all(r, "base");

    create_branch(r, "side", "").unwrap();
    put(r, "a.txt", "side\n");
    commit_all(r, "side commit");
    put(r, "side-wip.txt", "wip\n");
    stage_all(r).unwrap();
    stash_push(r).unwrap();

    checkout(r, "main").unwrap();
    put(r, "b.txt", "main\n");
    commit_all(r, "main commit");

    let cur_opts = LogOptions { current_branch: true, ..Default::default() };
    // Stash on another branch must not pull that branch's commits into current_branch.
    let l = log(r, &cur_opts).unwrap();
    assert!(!l.iter().any(|c| c.subject == "side commit"));
    assert!(!l.iter().any(|c| c.refs.iter().any(|rf| rf.kind == RefKind::Stash)));

    // Stash on the current branch is shown in current_branch mode.
    put(r, "main-wip.txt", "wip\n");
    stage_all(r).unwrap();
    stash_push(r).unwrap();
    let l = log(r, &cur_opts).unwrap();
    assert!(l.iter().any(|c| c.refs.iter().any(|rf| rf.kind == RefKind::Stash)));
    assert!(l.iter().any(|c| c.subject == "main commit"));
    assert!(!l.iter().any(|c| c.subject == "side commit"));
}

#[test]
fn merge_conflict() {
    let t = Temp::new("conflict");
    let r = t.0.as_path();
    init(r);
    put(r, "c.txt", "base\n");
    commit_all(r, "base");
    create_branch(r, "side", "").unwrap();
    put(r, "c.txt", "side\n");
    commit_all(r, "side");
    checkout(r, "main").unwrap();
    put(r, "c.txt", "main\n");
    commit_all(r, "main");
    assert_ne!(write(r, &["merge", "side"]).output().unwrap().code, 0);

    let st = status(r).unwrap();
    let c = entry(&st.unstaged, "c.txt");
    assert_eq!(c.kind, ChangeKind::Conflicted);
    assert!(diff_file(r, c, false).unwrap().contains("<<<<<<<"));
    discard(r, std::slice::from_ref(c)).unwrap();
    assert_eq!(get(r, "c.txt"), "main\n");
    put(r, "other.txt", "x");
    stage_all(r).unwrap();
    unstage_all(r).unwrap();
    assert!(r.join(".git/MERGE_HEAD").exists(), "merge must stay in progress");
}

#[test]
fn discovery_and_worktrees() {
    let t = Temp::new("discover");
    let root = t.0.as_path();
    let one = root.join("one");
    init(&one);
    init(&one.join("nested inside one"));
    init(&root.join("group/two"));
    init(&root.join("node_modules/dep"));
    init(&root.join("target/x"));
    init(&root.join(".hidden/x"));
    init(&root.join("d1/d2/d3/deep"));
    put(&one, "f", "x");
    stage(&one, &s(&["f"])).unwrap();
    commit(&one, "c", false).unwrap();
    let wt = root.join("wt");
    git(&one, &["worktree", "add", "-q", "-b", "wtb", wt.to_str().unwrap()]);

    assert!(wt.join(".git").is_file() && is_repo(&wt));
    assert!(!is_repo(root));
    assert_eq!(status(&wt).unwrap().branch, "wtb");
    assert_eq!(discover_repos(root, 3), [root.join("group/two"), one.clone(), wt]);
    assert_eq!(discover_repos(root, 4).len(), 4);
    assert_eq!(discover_repos(&one, 5), [one]);
    assert!(status(&root.join("missing")).is_err());
}

#[test]
fn reads_ignore_the_index_lock_and_hangs_are_killed() {
    let t = Temp::new("lock");
    let r = t.0.as_path();
    init(r);
    put(r, "f", "x\n");
    stage_all(r).unwrap();
    fs::write(r.join(".git/index.lock"), "").unwrap();
    assert_eq!(status(r).unwrap().staged.len(), 1);
    assert!(stage_all(r).unwrap_err().contains("index.lock"));
    fs::remove_file(r.join(".git/index.lock")).unwrap();

    let start = std::time::Instant::now();
    let result = write(r, &["-c", "alias.hang=!sleep 30", "hang"])
        .idle_timeout(std::time::Duration::from_secs(1))
        .run();
    let err = result.err().expect("must time out");
    assert!(err.contains("timed out"), "{err}");
    assert!(start.elapsed().as_secs() < 15);
}

#[test]
fn chunking() {
    let paths: Vec<String> = (0..1000).map(|i| format!("{i:0>50}")).collect();
    let c = chunks(&paths);
    assert!(c.len() > 1);
    assert_eq!(c.iter().map(|c| c.len()).sum::<usize>(), 1000);
    assert!(chunks(&[]).is_empty());
}

fn head(repo: &Path) -> String {
    status(repo).unwrap().head
}

#[test]
fn merge_rebase_pick_revert_reset_abort() {
    let t = Temp::new("ops");
    let r = t.0.as_path();
    init(r);
    put(r, "c.txt", "base\n");
    commit_all(r, "base");
    let base = head(r);
    assert_eq!(operation_in_progress(r), None);
    assert!(abort_operation(r).is_err());

    create_branch(r, "side", "").unwrap();
    put(r, "c.txt", "side\n");
    commit_all(r, "side conflicting");
    let conflicting = head(r);
    checkout(r, "main").unwrap();
    create_branch(r, "clean", "").unwrap();
    put(r, "clean.txt", "clean\n");
    commit_all(r, "clean change");
    let clean = head(r);
    checkout(r, "main").unwrap();
    put(r, "c.txt", "main\n");
    commit_all(r, "main change");
    let main = head(r);

    // Each conflicting operation is detected and can be aborted.
    assert!(merge(r, "side").unwrap_err().contains("CONFLICT"));
    assert_eq!(operation_in_progress(r), Some("merge"));
    abort_operation(r).unwrap();
    assert!(rebase(r, "side").is_err());
    assert_eq!(operation_in_progress(r), Some("rebase"));
    abort_operation(r).unwrap();
    assert!(cherry_pick(r, &conflicting).is_err());
    assert_eq!(operation_in_progress(r), Some("cherry-pick"));
    abort_operation(r).unwrap();
    assert!(revert(r, &base).is_err());
    assert_eq!(operation_in_progress(r), Some("revert"));
    abort_operation(r).unwrap();
    assert_eq!(operation_in_progress(r), None);
    assert_eq!((head(r), status(r).unwrap().change_count()), (main.clone(), 0));

    // A clean merge commit, reverted and cherry-picked relative to parent 1.
    merge(r, "clean").unwrap();
    let merged = head(r);
    assert!(r.join("clean.txt").exists());
    revert(r, &merged).unwrap();
    assert!(!r.join("clean.txt").exists());
    reset(r, &main, ResetMode::Hard).unwrap();
    cherry_pick(r, &merged).unwrap();
    assert!(r.join("clean.txt").exists());
    reset(r, &main, ResetMode::Hard).unwrap();
    cherry_pick(r, &clean).unwrap();

    reset(r, &main, ResetMode::Soft).unwrap();
    assert_eq!(status(r).unwrap().staged.len(), 1);
    reset(r, &main, ResetMode::Mixed).unwrap();
    let st = status(r).unwrap();
    assert_eq!((st.staged.len(), st.unstaged.len()), (0, 1));
    fs::remove_file(r.join("clean.txt")).unwrap();

    checkout(r, "clean").unwrap();
    rebase(r, "main").unwrap();
    assert_eq!(log(r, &LogOptions::default()).unwrap()[0].subject, "clean change");
    assert!(r.join("clean.txt").exists());

    // Worktrees keep their state in their own git folder.
    let wt = t.0.join("wt tree");
    git(r, &["worktree", "add", "-q", "-b", "wtb", wt.to_str().unwrap(), &main]);
    assert!(merge(&wt, "side").is_err());
    assert_eq!(operation_in_progress(&wt), Some("merge"));
    assert_eq!(operation_in_progress(r), None);
    abort_operation(&wt).unwrap();
    assert_eq!(operation_in_progress(&wt), None);
}

#[test]
fn branches_and_tags_management() {
    let t = Temp::new("manage");
    let bare = t.0.join("o.git");
    let r = t.0.join("work");
    fs::create_dir_all(&bare).unwrap();
    git(&bare, &["init", "-q", "--bare", "-b", "main"]);
    init(&r);
    put(&r, "f", "1\n");
    commit_all(&r, "one");
    git(&r, &["remote", "add", "origin", bare.to_str().unwrap()]);
    push(&r).unwrap();

    create_branch(&r, "x", "").unwrap();
    put(&r, "g", "g\n");
    commit_all(&r, "unmerged");
    push(&r).unwrap();
    checkout(&r, "main").unwrap();
    git(&r, &["tag", "x"]); // same name as the branch
    git(&r, &["push", "-q", "origin", "refs/tags/x"]);
    git(&r, &["tag", "-d", "x"]);

    rename_branch(&r, "x", "y/ž").unwrap();
    assert!(branches(&r).unwrap().iter().any(|b| b.name == "y/ž"));
    git(&r, &["branch", "--unset-upstream", "y/ž"]);
    assert!(delete_branch(&r, "y/ž", false).is_err(), "not merged");
    delete_branch(&r, "y/ž", true).unwrap();
    assert!(!branches(&r).unwrap().iter().any(|b| b.name == "y/ž"));

    delete_remote_branch(&r, "origin/x").unwrap();
    assert!(!branches(&r).unwrap().iter().any(|b| b.name == "origin/x"));
    assert_eq!(git(&bare, &["tag"]).trim(), "x", "tag must survive");
    assert!(delete_remote_branch(&r, "nowhere/x").is_err());

    create_tag(&r, "light", "", "").unwrap();
    create_tag(&r, "annotated", &head(&r), "Vydanie č. 1\n# kept").unwrap();
    assert_eq!(git(&r, &["cat-file", "-t", "light"]).trim(), "commit");
    assert_eq!(git(&r, &["cat-file", "-t", "annotated"]).trim(), "tag");
    assert!(git(&r, &["cat-file", "-p", "annotated"]).contains("Vydanie č. 1\n# kept"));
    delete_tag(&r, "light").unwrap();
    assert_eq!(git(&r, &["tag"]).trim(), "annotated");

    // Nothing starting with '-' reaches git as an option.
    let bad = "--force";
    assert!(merge(&r, bad).is_err());
    assert!(rebase(&r, bad).is_err());
    assert!(cherry_pick(&r, bad).is_err());
    assert!(revert(&r, bad).is_err());
    assert!(reset(&r, "--hard", ResetMode::Soft).is_err());
    assert!(delete_branch(&r, bad, false).is_err());
    assert!(delete_remote_branch(&r, "origin/--all").is_err());
    assert!(rename_branch(&r, "main", "-D").is_err());
    assert!(create_tag(&r, "-d", "", "").is_err());
    assert!(create_tag(&r, "ok", bad, "").is_err());
    assert!(delete_tag(&r, bad).is_err());
    assert!(checkout(&r, bad).is_err());
    assert!(create_branch(&r, bad, "").is_err());
    assert!(commit_message(&r, bad).is_err());
    let opts = LogOptions { branch: Some("--all".into()), ..Default::default() };
    assert!(log(&r, &opts).is_err());
}

#[test]
fn add_to_gitignore_creates_appends_and_dedups() {
    let dir = Temp::new("gitignore");
    let r = &dir.0;

    // Creates .gitignore when missing and skips ".gitignore" itself.
    add_to_gitignore(r, &["azurko.db".into(), ".gitignore".into()]).unwrap();
    assert_eq!(fs::read_to_string(r.join(".gitignore")).unwrap(), "azurko.db\n");

    // Appends with a newline if existing file lacks a trailing newline, and dedups.
    fs::write(r.join(".gitignore"), "target").unwrap();
    add_to_gitignore(
        r,
        &["target".into(), "logs\\app.log".into(), "logs/app.log".into()],
    )
    .unwrap();
    assert_eq!(fs::read_to_string(r.join(".gitignore")).unwrap(), "target\nlogs/app.log\n");
}

#[test]
fn purge_from_history_and_gitignore_removes_from_disk_history_and_ignores() {
    let dir = Temp::new("purge-history");
    let r = dir.0.as_path();
    init(r);

    put(r, "keep.txt", "v1\n");
    put(r, "secret.db", "db-v1\n");
    stage_all(r).unwrap();
    commit(r, "initial", false).unwrap();

    put(r, "secret.db", "db-v2\n");
    stage_all(r).unwrap();
    commit(r, "update db", false).unwrap();

    // Unrelated uncommitted change that should survive the purge.
    put(r, "keep.txt", "v1\nlocal edit\n");

    purge_from_history_and_gitignore(r, &["secret.db".into()]).unwrap();

    assert!(!r.join("secret.db").exists());
    assert_eq!(fs::read_to_string(r.join(".gitignore")).unwrap(), "secret.db\n");
    assert_eq!(fs::read_to_string(r.join("keep.txt")).unwrap(), "v1\nlocal edit\n");

    let hist = read(r, &["log", "--all", "--oneline", "--", "secret.db"]).run().unwrap();
    assert!(hist.text().trim().is_empty(), "history still contains secret.db: {}", hist.text());

    // Recreating secret.db on disk should now be ignored by Git.
    put(r, "secret.db", "new-local\n");
    let st = status(r).unwrap();
    assert!(!st.unstaged.iter().any(|c| c.path == "secret.db"));
    assert!(!st.staged.iter().any(|c| c.path == "secret.db"));
}

#[test]
fn commit_with_options_custom_author_dates_and_flags() {
    let dir = Temp::new("adv-commit");
    let r = dir.0.as_path();
    init(r);

    assert_eq!(commit_identity(r), ("Jožko Mrkvička".into(), "jozko@example.com".into()));
    assert!(!current_local_datetime_iso().is_empty());

    put(r, "a.txt", "hello\n");
    stage_all(r).unwrap();
    let opts = CommitOptions {
        message: "custom commit".into(),
        author_name: Some("Alice Dev".into()),
        author_email: Some("alice@example.com".into()),
        author_date: Some("2025-05-01 10:20:30 +0200".into()),
        committer_name: Some("Bob Rel".into()),
        committer_email: Some("bob@example.com".into()),
        committer_date: Some("2025-05-02 12:00:00 +0000".into()),
        signoff: true,
        ..Default::default()
    };
    commit_with_options(r, &opts).unwrap();

    let out = read(
        r,
        &["log", "-1", "--format=%an|%ae|%ai|%cn|%ce|%ci|%B"],
    )
    .output()
    .unwrap()
    .text();
    assert!(out.contains("Alice Dev|alice@example.com|2025-05-01 10:20:30 +0200"));
    assert!(out.contains("Bob Rel|bob@example.com|2025-05-02 12:00:00 +0000"));
    assert!(out.contains("Signed-off-by: Bob Rel <bob@example.com>"));

    // Allow empty commit without staged changes.
    let empty_opts = CommitOptions {
        message: "empty marker".into(),
        allow_empty: true,
        ..Default::default()
    };
    commit_with_options(r, &empty_opts).unwrap();
    let msg = commit_message(r, "HEAD").unwrap();
    assert_eq!(msg.trim(), "empty marker");
}
