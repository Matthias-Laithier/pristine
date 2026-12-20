macro_rules! fixtures {
    ($($path:literal => $source:expr),* $(,)?) => {
        &[$(($path, $source)),*]
    };
}
macro_rules! cases {
    ($($label:literal => ($($value:expr),* $(,)?)),* $(,)?) => {
        &[$(($label, $($value),*)),*]
    };
}
pub(crate) use {cases, fixtures};

use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use rustc_hash::FxHashMap;

pub(crate) use crate::reports::findings::{Finding, Severity};
use crate::reports::outcomes::Outcome;

const CODE_SUFFIXES: &str = ".py .ts .tsx .js .jsx .mjs .cjs .mts .cts .rs";
static NEXT_DIR: AtomicU64 = AtomicU64::new(0);

pub(crate) struct TempRepo {
    root: PathBuf,
    pub(crate) current: String,
    files: Vec<String>,
}

pub(crate) type RepoCase<'a> = (&'a str, &'a [(&'a str, &'a str)], &'a [(&'a str, usize, Severity)]);

impl TempRepo {
    pub(crate) fn new(label: &str) -> Self {
        let sequence = NEXT_DIR.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "pristine-architecture-b-{label}-{}-{sequence}",
            std::process::id()
        ));
        if root.exists() {
            std::fs::remove_dir_all(&root).expect("clear stale fixture");
        }
        std::fs::create_dir_all(&root).expect("create fixture");
        let current = std::fs::canonicalize(&root)
            .expect("canonical fixture")
            .to_string_lossy()
            .into_owned();
        Self {
            root,
            current,
            files: Vec::new(),
        }
    }

    pub(crate) fn write(&mut self, path: &str, text: &str) {
        let target = self.root.join(path);
        std::fs::create_dir_all(target.parent().expect("fixture parent")).expect("create parent");
        std::fs::write(target, text).expect("write fixture");
        self.files.push(path.to_string());
    }

    pub(crate) fn writes(&mut self, files: &[(&str, &str)]) {
        for (path, text) in files {
            self.write(path, text);
        }
    }

    pub(crate) fn git_init(&self) {
        let status = Command::new("git")
            .arg("-C")
            .arg(&self.root)
            .args(["init", "--quiet"])
            .status()
            .expect("run git init");
        assert!(status.success());
    }

    pub(crate) fn code_paths(&self) -> Vec<String> {
        let mut paths: Vec<String> = self
            .files
            .iter()
            .filter(|path| CODE_SUFFIXES.split(' ').any(|suffix| path.ends_with(suffix)))
            .cloned()
            .collect();
        paths.sort_unstable();
        paths.dedup();
        paths
    }

    pub(crate) fn all_paths(&self) -> Vec<String> {
        self.files.clone()
    }

    pub(crate) fn findings(&self) -> Vec<Finding> {
        let paths = self.all_paths();
        crate::checks::rules::dep_15_declared_deps::run_at(&paths, &self.current)
    }

    pub(crate) fn messages(&self) -> Vec<String> {
        self.findings().into_iter().map(|finding| finding.message).collect()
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

pub(crate) fn repo(label: &str, files: &[(&str, &str)]) -> TempRepo {
    let mut repo = TempRepo::new(label);
    repo.writes(files);
    repo
}

pub(crate) fn rust_repo(label: &str, manifest: &str, files: &[(&str, &str)]) -> TempRepo {
    let mut repo = TempRepo::new(label);
    repo.write("Cargo.toml", manifest);
    repo.writes(files);
    repo
}

pub(crate) fn run_dep14(repo: &TempRepo) -> Vec<Finding> {
    let paths = repo.code_paths();
    crate::checks::rules::dep_14_fullstack_parity::run_at(&paths, &paths, &repo.current)
}

pub(crate) fn git_repo(label: &str, files: &[(&str, &str)]) -> TempRepo {
    let mut repo = TempRepo::new(label);
    repo.git_init();
    repo.writes(files);
    repo
}

pub(crate) fn assert_locations(findings: &[Finding], expected: &[(&str, usize, Severity)]) {
    let actual: Vec<(&str, usize, Severity)> = findings
        .iter()
        .map(|finding| (finding.path.as_str(), finding.line, finding.severity))
        .collect();
    assert_eq!(actual.as_slice(), expected);
}

pub(crate) fn check_repo_cases(cases: &[RepoCase<'_>], run: fn(&TempRepo) -> Vec<Finding>) {
    for (label, files, expected) in cases {
        let repo = repo(label, files);
        assert_locations(&run(&repo), expected);
    }
}

pub(crate) fn assert_cached_parity(repo: &TempRepo, paths: &[String], exact: Vec<Finding>) {
    let outcomes: FxHashMap<String, Outcome> = paths
        .iter()
        .map(|path| {
            let absolute = format!("{}/{path}", repo.current);
            (path.clone(), crate::engine::inspect_file(&absolute))
        })
        .collect();
    let run = |outcomes: &FxHashMap<String, Outcome>| {
        crate::checks::rules::dep_15_declared_deps::run_at_with_outcomes(paths, &repo.current, outcomes)
    };
    assert_eq!(run(&outcomes), exact);
    let partial: FxHashMap<String, Outcome> = paths
        .iter()
        .step_by(2)
        .filter_map(|path| outcomes.get(path).map(|outcome| (path.clone(), outcome.clone())))
        .collect();
    assert_eq!(run(&partial), exact);
    assert_eq!(run(&FxHashMap::default()), exact);
}
