pub mod artifacts;
mod cache;
pub mod downloader;
pub mod processes;
pub mod resolver;
mod transport;

#[cfg(test)]
#[path = "tests/mod.rs"]
mod tests;

pub mod paths {
    use std::path::{Path, PathBuf};

    pub const NATIVE_CACHE_DIRECTORY: &str = ".pristine-native-tools";

    pub fn native_cache_directory(home: &Path) -> PathBuf {
        home.join(NATIVE_CACHE_DIRECTORY)
    }

    #[cfg(unix)]
    fn executable_file(path: &Path) -> bool {
        use std::os::unix::fs::PermissionsExt;
        path.metadata()
            .map(|metadata| metadata.is_file() && metadata.permissions().mode() & 0o111 != 0)
            .unwrap_or(false)
    }

    #[cfg(not(unix))]
    fn executable_file(path: &Path) -> bool {
        path.is_file()
    }

    pub(crate) fn find_installed(name: &str) -> Option<PathBuf> {
        let path = Path::new(name);
        if path.components().count() > 1 {
            return executable_file(path).then(|| path.to_path_buf());
        }
        std::env::var_os("PATH").and_then(|paths| {
            std::env::split_paths(&paths)
                .map(|directory| directory.join(name))
                .find(|candidate| executable_file(candidate))
        })
    }

    pub fn downloader_script_path() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join(file!())
            .with_file_name("downloader.rs")
    }
}
