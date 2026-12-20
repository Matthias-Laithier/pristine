use std::ops::Deref;

use crate::project::repository::loading::Project;
use crate::reports::findings::Finding;
use crate::reports::outcomes::Outcome;
use crate::syntax::{Language, ParsedFile};
use rustc_hash::FxHashMap;
use tree_sitter::Node;

pub const SOURCE_LANGUAGES: &[&str] = CheckLanguages::All.names();

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckLanguages {
    All,
    PythonOnly,
    ScriptOnly,
    TypeScriptOnly,
    RustOnly,
    PythonAndScript,
    PythonAndRust,
    ScriptAndRust,
    PythonAndTypeScript,
    JavaScriptOnly,
    PythonAndJavaScript,
    JavaScriptAndRust,
    TypeScriptAndRust,
    PythonJavaScriptAndRust,
    PythonTypeScriptAndRust,
}

impl CheckLanguages {
    pub const fn names(self) -> &'static [&'static str] {
        match self {
            Self::All => &["python", "javascript", "typescript", "rust"],
            Self::PythonOnly => &["python"],
            Self::ScriptOnly => &["javascript", "typescript"],
            Self::TypeScriptOnly => &["typescript"],
            Self::RustOnly => &["rust"],
            Self::PythonAndScript => &["python", "javascript", "typescript"],
            Self::PythonAndRust => &["python", "rust"],
            Self::ScriptAndRust => &["javascript", "typescript", "rust"],
            Self::PythonAndTypeScript => &["python", "typescript"],
            Self::JavaScriptOnly => &["javascript"],
            Self::PythonAndJavaScript => &["python", "javascript"],
            Self::JavaScriptAndRust => &["javascript", "rust"],
            Self::TypeScriptAndRust => &["typescript", "rust"],
            Self::PythonJavaScriptAndRust => &["python", "javascript", "rust"],
            Self::PythonTypeScriptAndRust => &["python", "typescript", "rust"],
        }
    }

    pub fn supports(self, language: Language) -> bool {
        let name = if language == Language::Tsx {
            "typescript"
        } else {
            language.as_str()
        };
        self.names().contains(&name)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FindingScope {
    Line,
    FileOnFirstLine,
    Function,
    EnclosingFunction,
    File,
    FileWithLine,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u64)]
pub enum Fact {
    Imports = 1,
    Graph = 1 << 1,
    Clones = 1 << 2,
    Structural = 1 << 3,
    Cohesion = 1 << 4,
    Contracts = 1 << 5,
    Types = 1 << 6,
    Singletons = 1 << 7,
    RustBackend = 1 << 8,
}

pub struct FileCheck {
    pub anchor: FindingScope,
    pub check_id: &'static str,
    pub title: &'static str,
    pub summary: &'static str,
    pub languages: CheckLanguages,
    pub run: fn(&ParsedFile) -> Vec<Finding>,
}

pub trait FileVisitor<'a> {
    fn visit(&mut self, parsed: &'a ParsedFile, node: Node<'a>);
    fn finish(self: Box<Self>, parsed: &'a ParsedFile, out: &mut Vec<Finding>);
}

#[derive(Clone, Copy)]
pub enum NodeVisitor {
    Stateless {
        kinds: fn(Language) -> &'static [&'static str],
        prefilter: fn(&ParsedFile) -> bool,
        visit: fn(&ParsedFile, Node<'_>, &mut Vec<Finding>),
    },
    Stateful {
        kinds: fn(Language) -> &'static [&'static str],
        start: for<'a> fn(&'a ParsedFile) -> Option<Box<dyn FileVisitor<'a> + 'a>>,
    },
}

impl NodeVisitor {
    pub fn kinds(self, language: Language) -> &'static [&'static str] {
        match self {
            Self::Stateless { kinds, .. } | Self::Stateful { kinds, .. } => kinds(language),
        }
    }

    pub fn run(self, parsed: &ParsedFile) -> Vec<Finding> {
        let kinds = self.kinds(parsed.language);
        let mut findings = Vec::new();
        if kinds.is_empty() {
            return findings;
        }
        match self {
            Self::Stateless { prefilter, visit, .. } if prefilter(parsed) => {
                for node in parsed.nodes_of(kinds) {
                    visit(parsed, node, &mut findings);
                }
            }
            Self::Stateful { start, .. } => {
                let Some(mut state) = start(parsed) else {
                    return findings;
                };
                for node in parsed.nodes_of(kinds) {
                    state.visit(parsed, node);
                }
                state.finish(parsed, &mut findings);
            }
            Self::Stateless { .. } => {}
        }
        findings
    }
}

pub struct VisitorFileCheck {
    pub check: FileCheck,
    pub visitor: NodeVisitor,
}

impl Deref for VisitorFileCheck {
    type Target = FileCheck;
    fn deref(&self) -> &Self::Target {
        &self.check
    }
}

pub struct PathCheckContext<'a> {
    pub files: &'a [String],
    pub outcomes: &'a FxHashMap<String, Outcome>,
    pub graph_files: Option<&'a [String]>,
}

pub struct PathCheck {
    pub anchor: FindingScope,
    pub facts: &'static [Fact],
    pub languages: &'static [&'static str],
    pub check_id: &'static str,
    pub title: &'static str,
    pub summary: &'static str,
    pub run: fn(&PathCheckContext) -> Vec<Finding>,
}

pub struct ProjectCheck {
    pub anchor: FindingScope,
    pub check_id: &'static str,
    pub title: &'static str,
    pub summary: &'static str,
    pub run: fn(&Project) -> Vec<Finding>,
}
