macro_rules! fixtures {
    ($($path:literal => $source:expr),* $(,)?) => {
        &[$(($path, $source)),*]
    };
}
pub(crate) use fixtures;

use crate::checks::core::placement::test_support::{
    TempRepo as PlacementTempRepo, context as path_context, no_outcomes,
};
use crate::checks::definitions::PathCheckContext;
use crate::reports::findings::{Finding, Severity};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::MutexGuard;
pub struct TempRepo(PlacementTempRepo);
impl TempRepo {
    pub fn new(label: &str) -> Self {
        Self(PlacementTempRepo::new(label))
    }
    pub fn path(&self) -> &Path {
        Path::new(self.0.root())
    }
}
pub fn with_repo<R>(root: &Path, operation: impl FnOnce() -> R) -> R {
    struct Restore {
        previous: PathBuf,
        _guard: MutexGuard<'static, ()>,
    }
    impl Drop for Restore {
        fn drop(&mut self) {
            let _ = env::set_current_dir(&self.previous);
        }
    }
    let guard = crate::TEST_CWD_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let previous = env::current_dir().expect("read current directory");
    env::set_current_dir(root).expect("change current directory");
    let restore = Restore {
        previous,
        _guard: guard,
    };
    let outcome = operation();
    drop(restore);
    outcome
}
pub fn write_tree<S: AsRef<str>, T: AsRef<str>>(root: &Path, files: &[(S, T)]) {
    for (name, content) in files {
        let target = root.join(name.as_ref());
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).expect("create fixture directory");
        }
        fs::write(&target, content.as_ref()).expect("write fixture file");
    }
}
pub fn run_path_check(
    root: &Path,
    paths: &[String],
    run: impl FnOnce(&PathCheckContext) -> Vec<Finding>,
) -> Vec<Finding> {
    with_repo(root, || {
        let outcomes = no_outcomes();
        let context = path_context(paths, &outcomes);
        run(&context)
    })
}
pub fn write_and_check<S: AsRef<str>, T: AsRef<str>>(
    repo: &TempRepo,
    files: &[(S, T)],
    run: fn(&PathCheckContext) -> Vec<Finding>,
) -> Vec<Finding> {
    write_tree(repo.path(), files);
    let paths: Vec<String> = files.iter().map(|(path, _)| path.as_ref().to_string()).collect();
    run_path_check(repo.path(), &paths, run)
}
pub fn check_repo_paths(repo: &TempRepo, paths: &[&str], run: fn(&PathCheckContext) -> Vec<Finding>) -> Vec<Finding> {
    let owned: Vec<String> = paths.iter().map(|path| (*path).to_string()).collect();
    run_path_check(repo.path(), &owned, run)
}
pub fn check_tree<S: AsRef<str>, T: AsRef<str>>(
    label: &str,
    files: &[(S, T)],
    run: fn(&PathCheckContext) -> Vec<Finding>,
) -> Vec<Finding> {
    let repo = TempRepo::new(label);
    write_and_check(&repo, files, run)
}
pub fn check_contract_tree<S: AsRef<str>, T: AsRef<str>>(
    label: &str,
    files: &[(S, T)],
    paths: &[&str],
) -> Vec<Finding> {
    let repo = TempRepo::new(label);
    write_tree(repo.path(), files);
    check_repo_paths(&repo, paths, crate::checks::rules::dep_7_contract_boundaries::CHECK.run)
}
pub fn expect_scoped(findings: &[Finding], check_id: &str, expected: &[(&str, Severity)]) {
    let actual: Vec<_> = findings
        .iter()
        .filter(|finding| finding.check_id == check_id)
        .map(|finding| (finding.path.as_str(), finding.severity))
        .collect();
    assert_eq!(actual.as_slice(), expected);
}
pub fn expect_errors(findings: &[Finding], check_id: &str, expected: &[(&str, usize)]) {
    let actual: Vec<_> = findings
        .iter()
        .filter(|finding| finding.check_id == check_id)
        .map(|finding| (finding.path.as_str(), finding.line, finding.severity))
        .collect();
    let expected: Vec<_> = expected
        .iter()
        .map(|(path, line)| (*path, *line, Severity::Error))
        .collect();
    assert_eq!(actual, expected);
}
pub fn locations(findings: &[Finding]) -> Vec<(String, usize)> {
    findings
        .iter()
        .map(|finding| (finding.path.clone(), finding.line))
        .collect()
}
pub fn expect_locations(findings: &[Finding], expected: &[(&str, usize)]) {
    let actual: Vec<_> = findings
        .iter()
        .map(|finding| (finding.path.as_str(), finding.line))
        .collect();
    assert_eq!(actual.as_slice(), expected);
}
pub fn lines(findings: &[Finding]) -> Vec<(usize, Severity)> {
    findings
        .iter()
        .map(|finding| (finding.line, finding.severity))
        .collect()
}
pub fn message_contains(findings: &[Finding], index: usize, text: &str) -> bool {
    findings[index].message.contains(text)
}
pub fn any_message(findings: &[Finding], text: &str) -> bool {
    findings.iter().any(|finding| finding.message.contains(text))
}
