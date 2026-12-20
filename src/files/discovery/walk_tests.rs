use std::path::{Path, PathBuf};

use crate::files::discovery::discover_files;
use crate::files::test_support::{TempDir, with_current_dir};

fn write_walk_fixture(temp: &TempDir) {
    for name in [
        "src/app.py",
        "src/.hidden/ignored.py",
        "src/.hidden-file",
        "src/vendor/ignored.py",
        "src/__pycache__/ignored.py",
        "files/vendor",
        "files/node_modules",
        "files/__pycache__",
    ] {
        temp.write(name, "content");
    }
}

fn discovered(temp: &TempDir, paths: &[&str]) -> Vec<String> {
    let paths: Vec<PathBuf> = paths.iter().map(PathBuf::from).collect();
    with_current_dir(temp.path(), || discover_files(&paths, &[]))
}

#[test]
fn fallback_walking_skips_hidden_vendored_and_cached_directories() {
    let temp = TempDir::new("walk");
    write_walk_fixture(&temp);
    assert_eq!(
        discovered(&temp, &["."]),
        ["files/__pycache__", "files/node_modules", "files/vendor", "src/app.py"]
    );
}

#[test]
fn explicit_directories_keep_hidden_and_vendored_content() {
    let temp = TempDir::new("walk-explicit");
    write_walk_fixture(&temp);
    assert_eq!(
        discovered(&temp, &["src/.hidden", "src/vendor", "src/__pycache__"]),
        [
            "src/.hidden/ignored.py",
            "src/__pycache__/ignored.py",
            "src/vendor/ignored.py"
        ]
    );
}

#[test]
fn explicit_files_keep_hidden_and_vendored_names() {
    let temp = TempDir::new("walk-files");
    write_walk_fixture(&temp);
    assert_eq!(
        discovered(&temp, &["src/.hidden-file", "src/vendor/ignored.py"]),
        ["src/.hidden-file", "src/vendor/ignored.py"]
    );
}

#[test]
fn explicit_duplicates_are_deduplicated() {
    let temp = TempDir::new("dedupe");
    temp.write("app.py", "value = 1\n");
    assert_eq!(discovered(&temp, &["app.py", "app.py"]), ["app.py"]);
}

#[cfg(unix)]
#[test]
fn fallback_resolves_symlinked_files_and_directories() {
    let temp = TempDir::new("symlinks");
    temp.mkdir("project");
    temp.mkdir("outside");
    temp.write("outside/target.py", "content");
    temp.write("outside/other.py", "content");
    temp.write(".hidden.py", "content");
    temp.symlink("project/file-link", Path::new("../outside/target.py"));
    temp.symlink("project/hidden-link", Path::new("../.hidden.py"));
    temp.symlink("project/broken-link", Path::new("../missing"));
    temp.symlink("project/directory-link", Path::new("../outside"));
    assert_eq!(discovered(&temp, &["project"]), [".hidden.py", "outside/target.py"]);
    assert_eq!(discovered(&temp, &["project/file-link"]), ["outside/target.py"]);
    assert_eq!(
        discovered(&temp, &["project/directory-link"]),
        ["outside/other.py", "outside/target.py"]
    );
    assert_eq!(discovered(&temp, &["project/broken-link"]), Vec::<String>::new());
}
