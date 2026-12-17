//! Test-only helpers: temporary directories, git fixtures, and a serialized
//! working-directory guard.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock};

static COUNTER: AtomicU64 = AtomicU64::new(0);

pub struct TempDir {
    path: PathBuf,
}

impl TempDir {
    pub fn new(label: &str) -> Self {
        let unique = COUNTER.fetch_add(1, Ordering::Relaxed);
        let raw = env::temp_dir().join(format!("pristine-files-{label}-{}-{unique}", std::process::id()));
        fs::create_dir_all(&raw).expect("create temporary directory");
        let path = PathBuf::from(crate::files::paths::realpath(&raw.to_string_lossy()));
        Self { path }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn write(&self, name: &str, content: &str) {
        let target = self.path.join(name);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).expect("create parent directory");
        }
        fs::write(&target, content).expect("write fixture file");
    }

    pub fn mkdir(&self, name: &str) {
        fs::create_dir_all(self.path.join(name)).expect("create fixture directory");
    }

    #[cfg(unix)]
    pub fn symlink(&self, name: &str, target: impl AsRef<Path>) {
        use std::os::unix::fs::symlink;

        let link = self.path.join(name);
        if let Some(parent) = link.parent() {
            fs::create_dir_all(parent).expect("create symlink parent");
        }
        symlink(target, link).expect("create symlink");
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn cwd_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

/// Serializes working-directory changes across parallel tests.
pub fn lock_cwd() -> MutexGuard<'static, ()> {
    cwd_lock().lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Runs `operation` with the process working directory set to `directory`.
pub fn with_current_dir<R>(directory: &Path, operation: impl FnOnce() -> R) -> R {
    struct Restore {
        previous: PathBuf,
    }

    impl Drop for Restore {
        fn drop(&mut self) {
            let _ = env::set_current_dir(&self.previous);
        }
    }

    let _guard = lock_cwd();
    let previous = env::current_dir().expect("read current directory");
    env::set_current_dir(directory).expect("change current directory");
    let restore = Restore { previous };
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

/// Initializes a repository with a deterministic identity.
pub fn init_repo(directory: &Path) {
    assert!(git(directory, &["init", "--quiet"]), "git init");
    assert!(git(directory, &["config", "user.email", "test@example.com"]));
    assert!(git(directory, &["config", "user.name", "Test"]));
}

pub fn commit_all(directory: &Path, message: &str) {
    assert!(git(directory, &["add", "-A"]), "git add");
    assert!(git(directory, &["commit", "-m", message]), "git commit");
}
