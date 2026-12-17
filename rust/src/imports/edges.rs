//! Shared import graph primitives: source files, signatures, and edges.

use std::fs::File;
use std::io::Read;
use std::path::Path;
use std::sync::OnceLock;

/// `(st_dev, st_ino, st_size, st_mtime_ns, st_ctime_ns)`, matching the Python
/// implementation and [`crate::reports::outcomes::FileSignature`].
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

/// Read a whole file as UTF-8 with replacement and capture its stat signature
/// from the same open descriptor, mirroring `open(...).read()` + `os.fstat`.
pub fn read_text_with_sig(path: &str) -> (String, Option<FileSignature>) {
    let mut file = match File::open(path) {
        Ok(file) => file,
        Err(_) => return (String::new(), None),
    };
    let signature = file.metadata().ok().map(|meta| stat_signature(&meta));
    let mut bytes = Vec::new();
    if file.read_to_end(&mut bytes).is_err() {
        return (String::new(), None);
    }
    (String::from_utf8_lossy(&bytes).into_owned(), signature)
}

/// `read_with_stat`: returns `None` when the file cannot be opened.
pub fn read_with_stat(path: &str) -> Option<(String, FileSignature)> {
    let mut file = File::open(path).ok()?;
    let meta = file.metadata().ok()?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).ok()?;
    Some((String::from_utf8_lossy(&bytes).into_owned(), stat_signature(&meta)))
}

/// Read a source file, returning `None` for unreadable files.
pub fn read_source_text(path: &str) -> Option<String> {
    std::fs::read(path)
        .ok()
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
}

#[derive(Debug, Clone)]
pub struct SourceFile {
    pub path: String,
    text: OnceLock<Option<String>>,
}

impl SourceFile {
    pub fn new(path: impl Into<String>, text: impl Into<String>) -> Self {
        let cell = OnceLock::new();
        let _ = cell.set(Some(text.into()));
        Self {
            path: path.into(),
            text: cell,
        }
    }

    /// Lazy source that only hits the filesystem when [`SourceFile::text`] is
    /// first called.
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

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ImportEdge {
    pub source: String,
    pub target: String,
    pub line: usize,
}

impl ImportEdge {
    pub fn new(source: impl Into<String>, target: impl Into<String>, line: usize) -> Self {
        Self {
            source: source.into(),
            target: target.into(),
            line,
        }
    }
}

/// Resolve a path-like string without requiring it to exist, falling back to
/// lexical normalisation.
pub fn realpath(path: &str) -> String {
    match std::fs::canonicalize(path) {
        Ok(resolved) => resolved.to_string_lossy().into_owned(),
        Err(_) => {
            if Path::new(path).is_absolute() {
                crate::imports::paths::normpath(path)
            } else if let Ok(cwd) = std::env::current_dir() {
                crate::imports::paths::normpath(&crate::imports::paths::join(&cwd.to_string_lossy(), path))
            } else {
                crate::imports::paths::normpath(path)
            }
        }
    }
}

pub fn cwd_realpath() -> String {
    std::env::current_dir()
        .ok()
        .and_then(|path| std::fs::canonicalize(path).ok())
        .map(|path| path.to_string_lossy().into_owned())
        .unwrap_or_else(|| String::from("."))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_file_lazy_and_eager() {
        let eager = SourceFile::new("a.py", "import os\n");
        assert_eq!(eager.text(), "import os\n");
        assert!(eager.is_loaded());
        assert_eq!(eager, SourceFile::new("a.py", "import os\n"));
        assert_ne!(eager, SourceFile::new("a.py", "import sys\n"));
    }

    #[test]
    fn lazy_source_reads_missing_file_as_empty() {
        let source = SourceFile::lazy("/definitely/not/a/real/file.py");
        assert_eq!(source.text(), "");
        assert!(source.is_loaded());
    }

    #[test]
    fn edge_helpers_are_value_based() {
        let edge = ImportEdge::new("a.py", "b.py", 3);
        assert_eq!(edge, ImportEdge::new("a.py", "b.py", 3));
        assert_ne!(edge, ImportEdge::new("a.py", "b.py", 4));
    }
}
