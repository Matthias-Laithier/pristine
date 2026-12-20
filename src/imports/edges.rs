use std::fs::File;
use std::io::Read;
use std::path::Path;
use std::sync::OnceLock;

use crate::imports::paths::{join, normpath};

pub type FileSignature = (u64, u64, u64, i128, i128);

pub fn stat_signature(meta: &std::fs::Metadata) -> FileSignature {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        (
            meta.dev(),
            meta.ino(),
            meta.size(),
            meta.mtime() as i128 * 1_000_000_000 + meta.mtime_nsec() as i128,
            meta.ctime() as i128 * 1_000_000_000 + meta.ctime_nsec() as i128,
        )
    }
    #[cfg(not(unix))]
    {
        let modified = meta
            .modified()
            .ok()
            .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|duration| duration.as_nanos() as i128)
            .unwrap_or(0);
        (0, 0, meta.len(), modified, modified)
    }
}

pub(crate) fn regular_stat(path: &str) -> Option<std::fs::Metadata> {
    std::fs::symlink_metadata(path)
        .ok()
        .filter(|meta| meta.file_type().is_file())
}

fn decode_utf8(bytes: Vec<u8>) -> String {
    String::from_utf8(bytes).unwrap_or_else(|err| String::from_utf8_lossy(err.as_bytes()).into_owned())
}

fn path_to_string(path: std::path::PathBuf) -> String {
    path.into_os_string()
        .into_string()
        .unwrap_or_else(|raw| raw.to_string_lossy().into_owned())
}

pub fn read_text_with_sig(path: &str) -> (String, Option<FileSignature>) {
    let Ok(mut file) = File::open(path) else {
        return (String::new(), None);
    };
    let meta = file.metadata().ok();
    let signature = meta.as_ref().map(stat_signature);
    let capacity = meta
        .as_ref()
        .and_then(|meta| usize::try_from(meta.len()).ok())
        .unwrap_or(0);
    let mut bytes = Vec::with_capacity(capacity);
    if file.read_to_end(&mut bytes).is_err() {
        return (String::new(), None);
    }
    (decode_utf8(bytes), signature)
}

pub fn read_with_stat(path: &str) -> Option<(String, FileSignature)> {
    let mut file = File::open(path).ok()?;
    let meta = file.metadata().ok()?;
    let mut bytes = Vec::with_capacity(usize::try_from(meta.len()).unwrap_or(0));
    file.read_to_end(&mut bytes).ok()?;
    Some((decode_utf8(bytes), stat_signature(&meta)))
}

pub fn read_source_text(path: &str) -> Option<String> {
    Some(decode_utf8(std::fs::read(path).ok()?))
}

fn lexical_realpath(path: &str) -> String {
    if Path::new(path).is_absolute() {
        return normpath(path);
    }
    let Ok(cwd) = std::env::current_dir() else {
        return normpath(path);
    };
    normpath(&join(&cwd.to_string_lossy(), path))
}

pub fn realpath(path: &str) -> String {
    std::fs::canonicalize(path)
        .map(path_to_string)
        .unwrap_or_else(|_| lexical_realpath(path))
}

pub fn cwd_realpath() -> String {
    std::env::current_dir()
        .ok()
        .and_then(|path| std::fs::canonicalize(path).ok())
        .map(path_to_string)
        .unwrap_or_else(|| String::from("."))
}

#[derive(Debug, Clone)]
pub struct SourceFile {
    pub path: String,
    text: OnceLock<Option<String>>,
}

impl SourceFile {
    pub fn new(path: impl Into<String>, text: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            text: OnceLock::from(Some(text.into())),
        }
    }

    pub fn lazy(path: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            text: OnceLock::new(),
        }
    }

    #[inline]
    pub fn text(&self) -> &str {
        self.text
            .get_or_init(|| read_source_text(&self.path))
            .as_deref()
            .unwrap_or("")
    }

    #[inline]
    pub fn is_loaded(&self) -> bool {
        self.text.get().is_some()
    }

    pub fn equals(&self, other: &Self) -> bool {
        self.path == other.path && self.text() == other.text()
    }
}

impl PartialEq for SourceFile {
    fn eq(&self, other: &Self) -> bool {
        self.equals(other)
    }
}

impl Eq for SourceFile {}

impl std::hash::Hash for SourceFile {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.path.hash(state);
        self.text().hash(state);
    }
}

impl std::fmt::Display for SourceFile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "SourceFile({:?})", self.path)
    }
}

pub use crate::cli::architecture::graph::ImportEdge;
