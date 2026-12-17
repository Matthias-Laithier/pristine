use std::path::{Path, PathBuf};

pub const NATIVE_CACHE_DIRECTORY: &str = ".pristine-native-tools";

pub fn native_cache_directory(home: &Path) -> PathBuf {
    home.join(NATIVE_CACHE_DIRECTORY)
}

pub fn downloader_script_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join(file!())
        .with_file_name("downloader.rs")
}
