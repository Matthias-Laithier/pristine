pub mod barrels;
pub mod cycles;
pub mod edges;
pub mod graph_cache;
pub mod import_cache;
pub mod paths;
pub mod python_imports;
pub mod python_modules;
pub mod python_statements;
pub mod repository;
pub mod rust_imports;
pub mod script_imports;

#[cfg(test)]
pub(crate) mod tests {
    mod core;
    mod graph;
    mod repository;
    mod script;

    use std::path::PathBuf;
    use std::process::Command;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static COUNTER: AtomicUsize = AtomicUsize::new(0);

    pub(crate) fn temp_path(label: &str) -> PathBuf {
        let counter = COUNTER.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!("pristine-imports-{}-{label}-{counter}", std::process::id()))
    }

    pub(crate) struct TempDir(pub PathBuf);

    impl TempDir {
        pub(crate) fn new(label: &str) -> Self {
            let path = temp_path(label);
            std::fs::create_dir_all(&path).expect("temp dir");
            Self(path)
        }

        pub(crate) fn new_repo(label: &str) -> Self {
            let directory = Self::new(label);
            let status = Command::new("git")
                .arg("-C")
                .arg(&directory.0)
                .args(["init", "--quiet"])
                .status()
                .expect("git init");
            assert!(status.success());
            directory
        }

        pub(crate) fn write(&self, name: &str, contents: &str) {
            let path = self.0.join(name);
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).expect("parents");
            }
            std::fs::write(path, contents).expect("write fixture");
        }

        pub(crate) fn path(&self) -> String {
            crate::imports::edges::realpath(&self.0.to_string_lossy())
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    pub(crate) fn rust_import(
        line: usize,
        path: &str,
        is_mod_decl: bool,
        in_test: bool,
    ) -> crate::imports::rust_imports::RustImport {
        crate::imports::rust_imports::RustImport {
            line,
            path: path.to_string(),
            is_mod_decl,
            in_test,
        }
    }
}
