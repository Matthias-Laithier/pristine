//! Shared fixtures for the architecture_a check tests.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::MutexGuard;
use std::sync::atomic::{AtomicU64, Ordering};

use rustc_hash::FxHashMap;

use crate::checks::definitions::PathCheckContext;
use crate::reports::findings::Finding;
use crate::reports::outcomes::Outcome;

static COUNTER: AtomicU64 = AtomicU64::new(0);

pub struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(label: &str) -> Self {
        let unique = COUNTER.fetch_add(1, Ordering::Relaxed);
        let raw = env::temp_dir().join(format!(
            "pristine-architecture-a-{label}-{}-{unique}",
            std::process::id()
        ));
        if raw.exists() {
            fs::remove_dir_all(&raw).expect("clear stale fixture directory");
        }
        fs::create_dir_all(&raw).expect("create fixture directory");
        let path = fs::canonicalize(&raw).unwrap_or(raw);
        Self { path }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

pub struct TempRepo {
    directory: TempDir,
}

impl TempRepo {
    pub fn new(label: &str) -> Self {
        let directory = TempDir::new(label);
        let status = std::process::Command::new("git")
            .arg("-C")
            .arg(directory.path())
            .args(["init", "--quiet"])
            .status()
            .expect("run git init");
        assert!(status.success(), "git init");
        Self { directory }
    }

    pub fn path(&self) -> &Path {
        self.directory.path()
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
        let outcomes: FxHashMap<String, Outcome> = FxHashMap::default();
        let context = PathCheckContext {
            files: paths,
            outcomes: &outcomes,
            graph_files: None,
        };
        run(&context)
    })
}
