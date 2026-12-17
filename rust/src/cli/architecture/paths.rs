use std::path::Path;
use std::sync::OnceLock;

use regex::Regex;

pub(crate) const VENDORED_DIRECTORIES: &[&str] = &[
    "node_modules",
    "bower_components",
    "vendor",
    "third_party",
    ".venv",
    "venv",
    "site-packages",
    ".mistral",
];
pub(crate) const CACHE_DIRECTORIES: &[&str] = &["__pycache__"];
const TEST_SUPPORT_FOLDERS: &[&str] = &["__mocks__", "testdata", "fixtures", "__fixtures__", "__snapshots__"];

pub(crate) fn posix_parts(path: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    if path.starts_with('/') {
        parts.push("/");
    }
    parts.extend(path.split('/').filter(|part| !part.is_empty() && *part != "."));
    parts
}

pub(crate) fn posix_parent(path: &str) -> String {
    let mut parts = posix_parts(path);
    if parts.is_empty() {
        return ".".to_string();
    }
    parts.pop();
    if parts.is_empty() {
        return if path.starts_with('/') { "/" } else { "." }.to_string();
    }
    if parts[0] == "/" {
        if parts.len() == 1 {
            "/".to_string()
        } else {
            format!("/{}", parts[1..].join("/"))
        }
    } else {
        parts.join("/")
    }
}

pub(crate) fn posix_name(path: &str) -> &str {
    match posix_parts(path).last().copied() {
        Some("/") | None => "",
        Some(name) => name,
    }
}

pub(crate) fn display_path(path: &Path) -> String {
    let raw = path.to_string_lossy();
    let prefix = if raw.starts_with("//") && !raw.starts_with("///") {
        "//"
    } else if raw.starts_with('/') {
        "/"
    } else {
        ""
    };
    let parts: Vec<&str> = raw.split('/').filter(|part| !part.is_empty() && *part != ".").collect();
    if parts.is_empty() {
        return if prefix.is_empty() { "." } else { prefix }.to_string();
    }
    format!("{prefix}{}", parts.join("/"))
}

fn test_file_regex() -> &'static Regex {
    static REGEX: OnceLock<Regex> = OnceLock::new();
    REGEX.get_or_init(|| {
        Regex::new(r"^(?:test_.+\.py|.+_test\.(?:py|[cm]?[jt]sx?)|.+\.(?:test|spec|cy)\.[cm]?[jt]sx?)$")
            .expect("valid test file regex")
    })
}

fn test_folder_regex() -> &'static Regex {
    static REGEX: OnceLock<Regex> = OnceLock::new();
    REGEX.get_or_init(|| {
        Regex::new(r"^(?:(?:.+[-_.])?(?:tests?|e2e)|testing|specs?|__tests__|cypress)$")
            .expect("valid test folder regex")
    })
}

pub(crate) fn is_test_folder(name: &str) -> bool {
    test_folder_regex().is_match(&name.to_lowercase())
}

pub(crate) fn holds_test_material(name: &str) -> bool {
    let lowered = name.to_lowercase();
    is_test_folder(&lowered) || TEST_SUPPORT_FOLDERS.contains(&lowered.as_str())
}

fn is_test_file(path: &str) -> bool {
    let parts = posix_parts(path);
    let parent_count = parts.len().saturating_sub(1);
    test_file_regex().is_match(posix_name(path)) || parts[..parent_count].contains(&"__tests__")
}

pub(crate) fn is_test_path(path: &str) -> bool {
    let parts = posix_parts(path);
    let parent_count = parts.len().saturating_sub(1);
    parts[..parent_count].iter().any(|part| holds_test_material(part))
        || is_test_file(path)
        || posix_name(path) == "conftest.py"
}

pub(crate) fn is_inspected_dir(name: &str) -> bool {
    !name.starts_with('.')
        && !VENDORED_DIRECTORIES.contains(&name)
        && !CACHE_DIRECTORIES.contains(&name)
        && !holds_test_material(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn posix_helpers_match_pure_path_behavior() {
        assert_eq!(posix_parent("a.py"), ".");
        assert_eq!(posix_parent("a/b.py"), "a");
        assert_eq!(posix_parent("a//b.py"), "a");
        assert_eq!(posix_parent("a/./b.py"), "a");
        assert_eq!(posix_parent("/a/b.py"), "/a");
        assert_eq!(posix_parent("/a"), "/");
        assert_eq!(posix_name("a/b.py"), "b.py");
        assert_eq!(posix_name("a/b/"), "b");
        assert_eq!(posix_parts("."), Vec::<&str>::new());
        assert_eq!(posix_parts("a/../b"), ["a", "..", "b"]);
        assert_eq!(display_path(Path::new("./")), ".");
        assert_eq!(display_path(Path::new("a//b/")), "a/b");
        assert_eq!(display_path(Path::new("")), ".");
        assert_eq!(display_path(Path::new("/")), "/");
        assert_eq!(display_path(Path::new("//")), "//");
        assert_eq!(display_path(Path::new("a/../b")), "a/../b");
    }

    #[test]
    fn recognizes_test_files_folders_and_support_material() {
        for path in [
            "tests/test_model.py",
            "pkg/test_model.py",
            "pkg/model_test.py",
            "src/model.test.ts",
            "src/model.spec.jsx",
            "src/model.cy.mjs",
            "__tests__/model.js",
            "testdata/model.py",
            "conftest.py",
            "pkg/conftest.py",
        ] {
            assert!(is_test_path(path), "{path}");
        }
        for path in ["src/model.py", "src/latest.py", "src/contest.py", "src/test"] {
            assert!(!is_test_path(path), "{path}");
        }
        assert!(is_test_folder("my-tests"));
        assert!(is_test_folder("e2e"));
        assert!(!is_test_folder("latest"));
    }
}
