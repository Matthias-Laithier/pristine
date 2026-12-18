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
        let root = std::env::temp_dir().join(format!("pristine-placement-{}-{label}-{sequence}", std::process::id()));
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

pub(crate) fn owned_fixture(label: &str, files: &[(String, String)]) -> (TempRepo, Vec<String>) {
    let repo = TempRepo::new(label);
    for (path, text) in files {
        repo.write(path, text);
    }
    let paths = files.iter().map(|(path, _)| path.clone()).collect();
    (repo, paths)
}

pub(crate) fn owned_files(files: &[(&str, &str)]) -> Vec<(String, String)> {
    files
        .iter()
        .map(|(path, text)| ((*path).to_string(), (*text).to_string()))
        .collect()
}

pub(crate) fn fixture(label: &str, files: &[(&str, &str)]) -> (TempRepo, Vec<String>) {
    owned_fixture(label, &owned_files(files))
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
