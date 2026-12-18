use super::*;
use crate::files::test_support::TempDir;

fn assert_temp_realpath(temp: &TempDir, path: &str, expected: &str) {
    let expected = temp.path().join(expected);
    assert_eq!(
        realpath(&temp.path().join(path).to_string_lossy()),
        expected.to_string_lossy()
    );
}

#[test]
fn python_names_and_suffixes_match_pathlib() {
    for (path, name, suffix) in [
        ("foo.py", "foo.py", ".py"),
        ("foo.min.js", "foo.min.js", ".js"),
        (".bashrc", ".bashrc", ""),
        ("foo.", "foo.", "."),
        ("foo..", "foo..", "."),
        ("a.b.", "a.b.", "."),
        (".env", ".env", ""),
        ("a.tar.gz", "a.tar.gz", ".gz"),
        ("a..b", "a..b", ".b"),
        (".a.b", ".a.b", ".b"),
        ("a/.b.c", ".b.c", ".c"),
        ("a.b/c", "c", ""),
        ("", "", ""),
        (".", "", ""),
        ("..", "..", ""),
        ("...", "...", ""),
        ("a/.", "a", ""),
        ("a//b", "b", ""),
        ("a/b/", "b", ""),
        ("/", "", ""),
        ("//", "", ""),
        ("//a/b", "b", ""),
        ("./a", "a", ""),
    ] {
        let actual = (python_name(path), python_suffix(python_name(path)));
        assert_eq!(actual, (name, suffix), "{path}");
    }
}

#[test]
fn pure_path_normalization_matches_posix_rules() {
    for (path, expected) in [
        ("a/./b", "a/b"),
        ("./a", "a"),
        ("a//b", "a/b"),
        ("a/../b", "a/../b"),
        ("../a", "../a"),
        ("a/b/", "a/b"),
        ("", "."),
        (".", "."),
        ("/a/../b", "/a/../b"),
        ("//a", "//a"),
        ("///a", "/a"),
        ("a/./../b", "a/../b"),
    ] {
        assert_eq!(pure_path_string(path), expected, "{path}");
    }
    for (path, expected) in [
        ("", "."),
        ("/", "/"),
        ("//", "//"),
        ("///a", "/a"),
        ("a/./b/../c", "a/c"),
        ("../a", "../a"),
        ("a/..", "."),
        ("a//b", "a/b"),
    ] {
        assert_eq!(normpath(path), expected, "{path}");
    }
}

#[test]
fn ancestor_checks_cover_special_forms() {
    for (first, second, expected) in [
        ("/a", "/a/b", true),
        ("/a/", "/a/b", true),
        ("/", "/a", true),
        ("/", "/", false),
        ("/a", "/ab", false),
        (".", "a", true),
        (".", ".", false),
        ("", "", false),
        ("a", "a/b", true),
        ("a", "a", false),
        ("./a", "./a/b", true),
        ("//a", "//a/b", true),
        ("//a", "//ab", false),
        ("/a", "//a/b", false),
        ("/é", "/é/x", true),
        ("/é", "/éx", false),
        ("/é", "/ê/x", false),
    ] {
        assert_eq!(is_ancestor(first, second), expected, "{first} {second}");
    }
}

#[test]
fn realpath_resolves_links_and_preserves_missing_paths() {
    let temp = TempDir::new("realpath");
    temp.mkdir("target");
    temp.write("target/file.py", "value = 1\n");
    temp.mkdir("nested");
    temp.symlink("nested/link", temp.path().join("target"));
    temp.symlink("nested/file-link", temp.path().join("target/file.py"));
    assert_temp_realpath(&temp, "nested/link", "target");
    assert_temp_realpath(&temp, "nested/file-link", "target/file.py");
    assert_temp_realpath(&temp, "nested/link/missing/./x/../y", "target/missing/y");

    let loops = TempDir::new("realpath-loop");
    loops.symlink("loop", loops.path().join("loop"));
    let resolved = realpath(&loops.path().join("loop/file.py").to_string_lossy());
    assert!(resolved.starts_with(loops.path().to_string_lossy().as_ref()));
    assert_temp_realpath(&loops, "does/not/exist.py", "does/not/exist.py");
}

#[test]
fn resolver_caches_ancestors_and_children() {
    let temp = TempDir::new("resolver");
    temp.mkdir("a/b");
    temp.symlink("a/b/link", temp.path().join("a"));
    let resolver = PathResolver::with_cache_ancestors();
    let base = temp.path().join("a/b/link");
    let resolved = resolver.resolve_dir(&base.to_string_lossy());
    assert_eq!(resolved, temp.path().join("a").to_string_lossy());
    assert_eq!(resolved, resolver.resolve_dir(&base.to_string_lossy()));
    let file = base.join("b/file.py");
    let candidate = resolver.resolve(&file.to_string_lossy(), None, None);
    assert_eq!(candidate, temp.path().join("a/b/file.py").to_string_lossy());
}

#[test]
fn fresh_file_stats_records_resolved_regular_files() {
    let temp = TempDir::new("fresh-stats");
    temp.write("plain.py", "value = 1\n");
    temp.symlink("link.py", temp.path().join("plain.py"));
    let cwd = temp.path().to_string_lossy().into_owned();
    let plain = temp.path().join("plain.py").to_string_lossy().into_owned();
    let guard = fresh_file_stats();
    let resolver = discovery_resolver(&cwd);
    assert_eq!(resolver.resolve_recorded(&plain), plain);
    assert!(discovered_file_stat(&plain).is_some_and(|stat| stat.is_file()));
    assert!(
        resolver
            .resolve_recorded(&temp.path().join("link.py").to_string_lossy())
            .ends_with("plain.py")
    );
    assert!(discovered_file_stats().is_some());
    drop(guard);
    assert!(discovered_file_stats().is_none());
}
