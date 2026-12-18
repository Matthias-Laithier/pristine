use crate::reports::findings::Finding;
use crate::reports::outcomes::Outcome;
use crate::syntax::ParsedFile;
use rustc_hash::FxHashMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckLanguages {
    All,
    PythonOnly,
    ScriptOnly,
    RustOnly,
    PythonAndScript,
}

pub struct FileCheck {
    pub check_id: &'static str,
    pub title: &'static str,
    pub summary: &'static str,
    pub languages: CheckLanguages,
    pub run: fn(&ParsedFile) -> Vec<Finding>,
}

pub struct PathCheckContext<'a> {
    pub files: &'a [String],
    pub outcomes: &'a FxHashMap<String, Outcome>,
    pub graph_files: Option<&'a [String]>,
}

pub struct PathCheck {
    pub check_id: &'static str,
    pub title: &'static str,
    pub summary: &'static str,
    pub run: fn(&PathCheckContext) -> Vec<Finding>,
}
