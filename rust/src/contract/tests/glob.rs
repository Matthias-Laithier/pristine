use super::*;

fn strings(items: &[&str]) -> Vec<String> {
    items.iter().map(|item| (*item).to_string()).collect()
}

#[test]
fn entrypoint_patterns_reuse_matchers_without_matching_nested_helpers() {
    let direct = "rules/*.rs";
    let nested = "rules/*/mod.rs";
    for (path, expected) in [
        ("rules/one.rs", true),
        ("rules/two/mod.rs", true),
        ("rules/two/helper.rs", false),
    ] {
        assert_eq!(matches_glob(path, direct) || matches_glob(path, nested), expected);
    }
}

#[test]
fn glob_matching_includes_descendants_and_respects_separators() {
    assert!(matches_glob("a/b.py", "a/*.py"));
    assert!(!matches_glob("a/b.py", "*.py"));
    assert!(matches_glob("a/b.py", "**/*.py"));
    assert!(matches_glob("generated/x.py", "generated"));
    assert!(matches_glob("generated/x.py", "generated/**"));
    assert!(!matches_glob("a/generated/x.py", "generated/**"));
    assert!(matches_glob("src/features/auth/x.py", "src/features/*"));
    assert!(matches_glob("foo/bar/baz", "foo/*"));
    assert!(matches_glob("a.py", "**/*.py"));
    assert!(matches_glob("a/c", "a/**/c"));
    assert!(matches_glob("foo/x/bar", "foo/**/bar"));
}

#[test]
fn glob_matching_handles_classes_literals_and_normalized_roots() {
    assert!(matches_glob("a/b", "a/[!a]"));
    assert!(!matches_glob("a/b", "a\\/b"));
    assert!(matches_glob("a\\b", "a\\b"));
    assert!(!matches_glob("a/b", "a["));
    assert!(matches_glob("a/[", "a/["));
    assert!(matches_glob("a/[]", "a/[]"));
    assert!(matches_glob("a/{b}", "a/{b}"));
    assert!(matches_glob("a/x[", "a/*["));
    assert!(!matches_glob("a/b", "a/{b}"));

    assert!(matches_glob("a/b/", "a/b"));
    assert!(matches_glob("a//b", "a/b"));
    assert!(matches_glob("a/./b", "a/b"));
    assert!(matches_glob("./a", "a"));
    assert!(!matches_glob("", "*"));
    assert!(matches_glob("", "**"));
    assert!(!matches_glob("", "**/*"));
    assert!(!matches_glob(".", "*"));
    assert!(!matches_glob("/", "/*"));
    assert!(matches_glob("//a", "//a"));
    assert!(!matches_glob("//a", "/a"));
    assert!(matches_glob("///a", "/a"));
    assert!(matches_glob("a/b", "a//b"));
    assert!(matches_glob("a/b", "a/./b"));
    assert!(matches_glob("a", "./a"));
    assert!(matches_glob("a/b", "."));
    assert!(!matches_glob("anything", "/"));
    assert!(!matches_glob("anything", ""));
}

#[test]
fn adjusts_excludes_for_cwd_inside_and_outside_root() {
    let patterns = strings(&["generated/**", "src/generated/**", "/absolute/**"]);
    assert_eq!(cwd_exclude_patterns_at(&patterns, Some("/repo"), "/repo"), patterns);
    assert_eq!(
        cwd_exclude_patterns_at(&strings(&["src/generated/**", "other/**"]), Some("/repo"), "/repo/src"),
        strings(&["src/generated/**", "other/**", "generated/**"])
    );
    assert_eq!(
        cwd_exclude_patterns_at(&strings(&["generated/**"]), Some("/repo/app"), "/repo"),
        strings(&["app/generated/**"])
    );
    assert_eq!(
        cwd_exclude_patterns_at(&strings(&["/generated/**", "///"]), Some("/repo/app"), "/other"),
        strings(&["/repo/app/generated/**"])
    );
    assert_eq!(cwd_exclude_patterns_at(&patterns, None, "/ anywhere "), patterns);
}
