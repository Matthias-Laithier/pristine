//! Temporary project directories for project-check tests.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

static COUNTER: AtomicUsize = AtomicUsize::new(0);

/// A throwaway directory populated with project files.
pub struct TempProject {
    directory: PathBuf,
}

impl TempProject {
    pub fn new() -> Self {
        let unique = COUNTER.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.subsec_nanos())
            .unwrap_or(0);
        let directory = std::env::temp_dir().join(format!("pristine-project-{}-{nanos}-{unique}", std::process::id()));
        fs::create_dir_all(&directory).expect("create temp project");
        Self { directory }
    }

    pub fn path(&self) -> PathBuf {
        self.directory.clone()
    }

    pub fn write(&self, relative: &str, content: &str) {
        let target = self.directory.join(relative);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).expect("create parent directory");
        }
        fs::write(target, content).expect("write project file");
    }
}

impl Default for TempProject {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.directory).ok();
    }
}
