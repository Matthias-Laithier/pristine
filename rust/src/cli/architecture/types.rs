use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::PathBuf;

use serde::Serialize;

pub const EXIT_CLEAN: i32 = 0;
pub const EXIT_THRESHOLD_EXCEEDED: i32 = 1;
pub const EXIT_USAGE: i32 = 2;
pub const EXIT_UNRESOLVED: i32 = 3;

pub type DependencyGraph = BTreeMap<String, Vec<String>>;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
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

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ImportGraph {
    pub sources: BTreeSet<String>,
    pub edges: Vec<ImportEdge>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ScopedGraph {
    pub prod_files: Vec<String>,
    pub test_files: Vec<String>,
    pub prod_edges: Vec<ImportEdge>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CliOutput {
    pub exit_code: i32,
    pub stdout: String,
    pub stderr: String,
}

impl CliOutput {
    pub fn stdout(exit_code: i32, stdout: String) -> Self {
        Self {
            exit_code,
            stdout,
            stderr: String::new(),
        }
    }

    pub fn stderr(exit_code: i32, stderr: String) -> Self {
        Self {
            exit_code,
            stdout: String::new(),
            stderr,
        }
    }
}

pub trait ArchitectureBackend {
    fn discover_files(&self, paths: &[PathBuf], excludes: &[String]) -> Vec<String>;

    fn import_graph(&self, paths: &[String]) -> ImportGraph;

    fn discover_changed_files(
        &self,
        paths: &[PathBuf],
        excludes: &[String],
        diff: Option<&str>,
    ) -> Option<Vec<String>> {
        let _ = (paths, excludes, diff);
        None
    }

    fn workspace_root(&self, paths: &[PathBuf]) -> PathBuf {
        super::paths::workspace_root(paths)
    }
}

pub(crate) fn json_pretty<T: Serialize>(value: &T) -> String {
    match serde_json::to_string_pretty(value) {
        Ok(rendered) => {
            let mut output = escape_non_ascii(&rendered);
            output.push('\n');
            output
        }
        Err(_) => "{}\n".to_string(),
    }
}

pub(crate) fn json_string(value: &str) -> String {
    serde_json::to_string(value).map_or_else(|_| "\"\"".to_string(), |rendered| escape_non_ascii(&rendered))
}

fn escape_non_ascii(rendered: &str) -> String {
    let mut output = String::with_capacity(rendered.len());
    for character in rendered.chars() {
        let code = character as u32;
        if character.is_ascii() && character != '\u{7f}' {
            output.push(character);
        } else if code <= 0xffff {
            let _ = write!(output, "\\u{code:04x}");
        } else {
            let adjusted = code - 0x1_0000;
            let high = 0xd800 + (adjusted >> 10);
            let low = 0xdc00 + (adjusted & 0x3ff);
            let _ = write!(output, "\\u{high:04x}\\u{low:04x}");
        }
    }
    output
}
