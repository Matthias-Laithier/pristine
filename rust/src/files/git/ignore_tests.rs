use crate::files::git::ignore::{IGNORE_FILE, Layer, Pattern, ancestor_layers, is_ignored};
use crate::files::test_support::TempDir;

const SEGMENT_CASES: [(&str, &str, bool, bool); 28] = [
    ("*.log", "nested/deep.log", false, true),
    ("*.log", "nested/deep.logs", false, false),
    ("dist/", "dist", true, true),
    ("dist/", "dist", false, false),
    ("/top.py", "top.py", false, true),
    ("/top.py", "nested/top.py", false, false),
    ("sub/anchored.py", "sub/anchored.py", false, true),
    ("sub/anchored.py", "other/sub/anchored.py", false, false),
    ("docs/*.md", "docs/readme.md", false, true),
    ("docs/*.md", "docs/nested/readme.md", false, false),
    ("a/**/mid.py", "a/b/c/mid.py", false, true),
    ("a/**/mid.py", "a/mid.py", false, true),
    ("**/deep.py", "deep.py", false, true),
    ("**/deep.py", "a/b/deep.py", false, true),
    ("docs/**", "docs/a/b.md", false, true),
    ("docs/**", "docs", true, false),
    ("a?c.py", "abc.py", false, true),
    ("a?c.py", "a/c.py", false, false),
    ("a[b-d]e.py", "ace.py", false, true),
    ("a[b-d]e.py", "aee.py", false, false),
    ("a[!b]e.py", "ace.py", false, true),
    ("a[!b]e.py", "abe.py", false, false),
    ("a[^b]e.py", "ace.py", false, true),
    ("a[^b]e.py", "abe.py", false, false),
    ("*", "anything.py", false, true),
    ("*", "nested/anything.py", false, true),
    ("nested/*", "nested/a/b.py", false, false),
    ("nested/*", "nested/a.py", false, true),
];

fn matches(pattern: &str, relative: &str, is_directory: bool) -> bool {
    Pattern::parse(pattern)
        .expect("pattern")
        .matches(relative, is_directory)
}

#[test]
fn literal_and_wildcard_patterns_match_whole_segments() {
    for (pattern, relative, is_directory, expected) in SEGMENT_CASES {
        assert_eq!(matches(pattern, relative, is_directory), expected, "{pattern}");
    }
}

#[test]
fn wildcard_segments_match_like_git() {
    for (pattern, relative, expected) in [
        ("wild*/x.py", "wildcard/x.py", true),
        ("wild*/x.py", "wild/x.py", true),
        ("ab**cd.py", "abcd.py", true),
        ("ab**cd.py", "abxyzcd.py", true),
        ("a*b*c.py", "axxbyyc.py", true),
        ("a*b*c.py", "axxbyy.py", false),
        ("*.py", ".hidden.py", true),
        ("[abc].py", "b.py", true),
        ("[abc].py", "d.py", false),
    ] {
        assert_eq!(matches(pattern, relative, false), expected, "{pattern}");
    }
}

#[test]
fn comments_negations_and_escapes_follow_gitignore_rules() {
    assert!(Pattern::parse("# comment").is_none());
    assert!(Pattern::parse("").is_none());
    assert!(Pattern::parse("/").is_none());
    let negated = Pattern::parse("!keep.log").expect("negated");
    assert!(negated.negated());
    assert!(negated.matches("keep.log", false));
    for (pattern, relative) in [
        ("trailing   ", "trailing"),
        ("my\\ file.py", "my file.py"),
        ("\\!bang.py", "!bang.py"),
        ("star\\*literal.py", "star*literal.py"),
    ] {
        assert!(matches(pattern, relative, false), "{pattern}");
    }
}

#[test]
fn layers_apply_in_priority_order() {
    let temp = TempDir::new("ignore-layers");
    temp.write("root-ignore", "*.log\n!keep.log\n");
    let root = Layer::load("", &temp.path().join("root-ignore")).expect("root layer");
    assert_eq!(root.decision("a.log", false), Some(true));
    assert_eq!(root.decision("keep.log", false), Some(false));
    assert_eq!(root.decision("nested/keep.log", false), Some(false));
    assert_eq!(root.decision("a.py", false), None);

    temp.write("nested/.gitignore", "keep.log\n");
    let nested = Layer::load("nested", &temp.path().join("nested/.gitignore")).expect("nested layer");
    assert_eq!(nested.decision("nested/keep.log", false), Some(true));
    assert_eq!(nested.decision("keep.log", false), None);
    assert_eq!(nested.decision("other/keep.log", false), None);

    let layers = vec![root, nested];
    assert!(is_ignored(&layers, "nested/keep.log", false));
    assert!(!is_ignored(&layers, "keep.log", false));
}

#[test]
fn later_literal_patterns_override_earlier_wildcards() {
    let temp = TempDir::new("ignore-order");
    temp.write("order-ignore", "!*.log\nkeep.log\n");
    let layer = Layer::load("", &temp.path().join("order-ignore")).expect("order layer");
    assert_eq!(layer.decision("keep.log", false), Some(true));
    assert_eq!(layer.decision("other.log", false), Some(false));
    assert_eq!(layer.decision("other.py", false), None);
}

#[test]
fn ancestor_layers_cover_every_directory_above_the_prefix() {
    let temp = TempDir::new("ignore-ancestors");
    temp.write(IGNORE_FILE, "root.log\n");
    temp.write("a/.gitignore", "a.log\n");
    temp.write("a/b/.gitignore", "b.log\n");
    let layers = ancestor_layers(temp.path(), "a/b");
    assert_eq!(layers.len(), 2);
    assert!(is_ignored(&layers, "root.log", false));
    assert!(is_ignored(&layers, "a/a.log", false));
    assert!(!is_ignored(&layers, "a/b/b.log", false));
    assert!(ancestor_layers(temp.path(), "").is_empty());
}
