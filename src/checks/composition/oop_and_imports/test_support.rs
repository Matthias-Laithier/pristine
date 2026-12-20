use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::MutexGuard;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::reports::findings::Finding;
use crate::syntax::{Language, ParsedFile};

static COUNTER: AtomicU64 = AtomicU64::new(0);

pub fn parse(path: &str, source: &str, language: Language) -> ParsedFile {
    let is_test = path.starts_with("tests/")
        || path.starts_with("test_")
        || path.contains(".test.")
        || path.ends_with("conftest.py");
    ParsedFile::parse(path.to_string(), language, source.to_string(), is_test).expect("parse fixture")
}

pub fn lines(findings: &[Finding]) -> Vec<usize> {
    findings.iter().map(|finding| finding.line).collect()
}

pub struct TempDir {
    path: PathBuf,
}

impl TempDir {
    pub fn new(label: &str) -> Self {
        let unique = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("pristine-oop-imports-{label}-{}-{unique}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create temporary directory");
        let temp = Self {
            path: fs::canonicalize(&path).unwrap_or(path),
        };
        assert!(git(temp.path(), &["init", "--quiet"]), "git init");
        assert!(git(temp.path(), &["config", "user.email", "test@example.com"]));
        assert!(git(temp.path(), &["config", "user.name", "Test"]));
        temp
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn write(&self, name: &str, content: &str) {
        let target = self.path.join(name);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).expect("create fixture parent");
        }
        fs::write(target, content).expect("write fixture");
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

pub fn with_current_dir<R>(directory: &Path, operation: impl FnOnce() -> R) -> R {
    struct Restore {
        previous: PathBuf,
        _guard: MutexGuard<'static, ()>,
    }

    impl Drop for Restore {
        fn drop(&mut self) {
            let _ = std::env::set_current_dir(&self.previous);
        }
    }

    let guard = crate::TEST_CWD_LOCK.lock().unwrap_or_else(|error| error.into_inner());
    let previous = std::env::current_dir().expect("read current directory");
    std::env::set_current_dir(directory).expect("change current directory");
    let restore = Restore {
        previous,
        _guard: guard,
    };
    let outcome = operation();
    drop(restore);
    outcome
}

pub fn git_available() -> bool {
    Command::new("git")
        .arg("--version")
        .output()
        .is_ok_and(|output| output.status.success())
}

pub fn git(directory: &Path, arguments: &[&str]) -> bool {
    Command::new("git")
        .arg("-C")
        .arg(directory)
        .args(["-c", "commit.gpgsign=false", "-c", "tag.gpgsign=false"])
        .args(arguments)
        .output()
        .is_ok_and(|output| output.status.success())
}

pub fn commit_all(directory: &Path, message: &str) {
    assert!(git(directory, &["add", "-A"]), "git add");
    assert!(git(directory, &["commit", "--quiet", "-m", message]), "git commit");
}
