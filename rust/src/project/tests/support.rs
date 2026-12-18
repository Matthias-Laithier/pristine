use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::project::repository::loading::{Project, load_project};
use crate::reports::findings::{Finding, Severity};

static COUNTER: AtomicUsize = AtomicUsize::new(0);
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
    pub fn with_files(files: &[(&str, &str)]) -> Self {
        let project = Self::new();
        for (path, content) in files {
            project.write(path, content);
        }
        project
    }
    pub fn with_makefile(content: &str) -> Self {
        Self::with_files(&[("Makefile", content)])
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
        let _ = fs::remove_dir_all(&self.directory);
    }
}
pub fn args(values: &[&str]) -> Vec<String> {
    values.iter().map(|value| (*value).to_string()).collect()
}
pub fn loaded(project: &TempProject) -> Project {
    load_project(&project.path())
}
pub fn findings(project: &TempProject, checks: &[fn(&Project) -> Vec<Finding>]) -> Vec<Finding> {
    let loaded = loaded(project);
    checks.iter().flat_map(|check| check(&loaded)).collect()
}
pub fn messages(project: &TempProject, checks: &[fn(&Project) -> Vec<Finding>]) -> Vec<String> {
    findings(project, checks)
        .into_iter()
        .map(|finding| finding.message)
        .collect()
}
pub fn severity_messages(project: &TempProject, checks: &[fn(&Project) -> Vec<Finding>]) -> Vec<(Severity, String)> {
    findings(project, checks)
        .into_iter()
        .map(|finding| (finding.severity, finding.message))
        .collect()
}
pub fn summaries(project: &TempProject, checks: &[fn(&Project) -> Vec<Finding>]) -> Vec<(Severity, String, usize)> {
    findings(project, checks)
        .into_iter()
        .map(|finding| (finding.severity, finding.message, finding.line))
        .collect()
}
