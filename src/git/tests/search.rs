//! Text search in files.
use super::*;

#[test]
fn content_search() {
    let t = Temp::new("search");
    let r = t.0.as_path();
    init(r);
    put(r, "a.txt", "Hello World\nhello hello\nnothing\n");
    put(r, "src/b.cs", "class Hello { }\n\tHELLOWORLD\n");
    put(r, "src/deep/c.md", "say hello\n");
    commit_all(r, "base");
    put(r, "new.txt", "untracked hello\n");
    let q = |pattern: &str| SearchQuery { pattern: pattern.into(), ..Default::default() };

    let all = search_content(r, &q("hello")).unwrap();
    assert_eq!(all.files.len(), 4);
    assert_eq!(all.matches, 7);
    let a = all.files.iter().find(|f| f.path == "a.txt").unwrap();
    assert_eq!((a.lines.len(), a.matches), (2, 3));
    assert_eq!(a.lines[1].ranges, vec![0..5, 6..11]);

    let case = SearchQuery { case_sensitive: true, ..q("Hello") };
    assert_eq!(search_content(r, &case).unwrap().matches, 2);
    let word = SearchQuery { whole_word: true, ..q("hello") };
    assert_eq!(search_content(r, &word).unwrap().matches, 6);
    let re = SearchQuery { regex: true, ..q("hel+o\\s+W") };
    assert_eq!(search_content(r, &re).unwrap().matches, 1);
    assert!(search_content(r, &SearchQuery { regex: true, ..q("(") }).is_err());
    // A pattern is not an option.
    assert_eq!(search_content(r, &q("-x")).unwrap().matches, 0);

    let cs = SearchQuery { include: "*.cs".into(), ..q("hello") };
    assert_eq!(search_content(r, &cs).unwrap().files.len(), 1);
    let src = SearchQuery { include: "src".into(), ..q("hello") };
    assert_eq!(search_content(r, &src).unwrap().files.len(), 2);
    let ex = SearchQuery { exclude: "src/deep, *.txt".into(), ..q("hello") };
    let files: Vec<_> = search_content(r, &ex).unwrap().files.into_iter().map(|f| f.path).collect();
    assert_eq!(files, vec!["src/b.cs"]);
    assert_eq!(search_content(r, &q("")).unwrap().matches, 0);
}
