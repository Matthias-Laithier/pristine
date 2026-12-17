use std::path::{Path, PathBuf};

use rustc_hash::FxHashSet;

use crate::files::path_roles::{PYTEST_CONFTEST, TEST_FILE_NAME, holds_test_material};
use crate::files::paths::pure_path_string;
use crate::reports::findings::{Finding, Severity};

pub(crate) fn finding(path: &str, line: usize, check_id: &str, severity: Severity, message: String) -> Finding {
    Finding::code(path, line, check_id, severity, message)
}

pub(crate) fn dir_of(path: &str) -> &str {
    match path.rfind('/') {
        None => "",
        Some(0) => "/",
        Some(index) => &path[..index],
    }
}

pub(crate) fn base_name(path: &str) -> &str {
    path.rsplit_once('/').map_or(path, |(_, name)| name)
}

pub(crate) fn parent_parts(path: &str) -> Vec<&str> {
    dir_of(path)
        .split('/')
        .filter(|part| !part.is_empty() && *part != ".")
        .collect()
}

pub(crate) fn source_path(path: &str) -> String {
    if path.is_empty() {
        return ".".to_string();
    }
    if path.contains("//")
        || path.contains("/./")
        || path.starts_with("./")
        || path.ends_with('/')
        || path.ends_with("/.")
    {
        pure_path_string(path)
    } else {
        path.to_string()
    }
}

pub(crate) fn is_test_name(name: &str) -> bool {
    name == PYTEST_CONFTEST || TEST_FILE_NAME.is_match(name)
}

pub(crate) fn is_test_directory(directory: &str) -> bool {
    directory.split('/').any(holds_test_material)
}

pub(crate) fn disk_path(base: &str, path: &str) -> PathBuf {
    let candidate = Path::new(path);
    if candidate.is_absolute() {
        candidate.to_path_buf()
    } else {
        Path::new(base).join(candidate)
    }
}

pub(crate) fn absolute_path(base: &str, path: &str) -> String {
    disk_path(base, path).to_string_lossy().into_owned()
}

pub(crate) fn sorted_names(names: &FxHashSet<String>) -> Vec<String> {
    let mut names: Vec<String> = names.iter().cloned().collect();
    names.sort_unstable();
    names
}

#[cfg(test)]
pub(crate) mod test_support {
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicUsize, Ordering};

    use rustc_hash::FxHashMap;

    use crate::checks::definitions::PathCheckContext;
    use crate::reports::outcomes::Outcome;
    use crate::syntax::{Language, ParsedFile};

    pub(crate) struct TempRepo {
        root: PathBuf,
        resolved: PathBuf,
    }

    impl TempRepo {
        pub(crate) fn new(label: &str) -> Self {
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let sequence = NEXT.fetch_add(1, Ordering::Relaxed);
            let root =
                std::env::temp_dir().join(format!("pristine-placement-{}-{label}-{sequence}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            std::fs::create_dir_all(&root).expect("create temp repository");
            let status = std::process::Command::new("git")
                .arg("-C")
                .arg(&root)
                .args(["init", "--quiet"])
                .status()
                .expect("git init");
            assert!(status.success());
            let resolved = std::fs::canonicalize(&root).unwrap_or_else(|_| root.clone());
            Self { root, resolved }
        }

        pub(crate) fn write(&self, path: &str, text: &str) {
            let target = self.root.join(path);
            std::fs::create_dir_all(target.parent().expect("file parent")).expect("create parent");
            std::fs::write(target, text).expect("write fixture");
        }

        pub(crate) fn root(&self) -> &str {
            self.resolved.to_str().expect("UTF-8 temp path")
        }

        pub(crate) fn paths(&self, paths: &[&str]) -> Vec<String> {
            paths.iter().map(|path| (*path).to_string()).collect()
        }
    }

    impl Drop for TempRepo {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    pub(crate) fn parse(path: &str, text: &str, language: Language) -> ParsedFile {
        let is_test = crate::files::path_roles::is_test_path(Path::new(path));
        ParsedFile::parse(path.to_string(), language, text.to_string(), is_test).expect("parse fixture")
    }

    pub(crate) fn context<'a>(files: &'a [String], outcomes: &'a FxHashMap<String, Outcome>) -> PathCheckContext<'a> {
        PathCheckContext {
            files,
            outcomes,
            graph_files: None,
        }
    }

    pub(crate) fn no_outcomes() -> FxHashMap<String, Outcome> {
        FxHashMap::default()
    }
}
