use std::path::Path;

use tree_sitter::{Node, Tree};

use rayon::prelude::*;
use rustc_hash::FxHashMap;

use crate::files::classification::is_generated;
use crate::reports::findings::{Finding, Severity};
use crate::reports::outcomes::Outcome;
use crate::syntax::{Language, parse_file, parse_tree};

use super::super::io::source as io;
use super::shapes::{ShapeTable, table_for};

pub const SYNTAX_RECOVERY_REASON: &str = "clone extraction could not parse JS/TS without syntax recovery";

const PARSE_FAILURE_PREFIX: &str = "could not parse as ";
const PARSE_FAILURE_SUFFIX: &str = ": the parser recovered from a syntax error";
const SCRIPT_LANGUAGE_NAMES: &[&str] = &["javascript", "typescript", "tsx"];

pub struct ScriptSource {
    pub text: String,
    pub tree: Tree,
    pub language: Language,
}

impl ScriptSource {
    pub fn root(&self) -> Node<'_> {
        self.tree.root_node()
    }

    pub fn bytes(&self) -> &[u8] {
        self.text.as_bytes()
    }

    pub fn table(&self) -> &'static ShapeTable {
        table_for(self.language)
    }
}

pub fn is_parse_failure(reason: &str) -> bool {
    let Some(rest) = reason.strip_prefix(PARSE_FAILURE_PREFIX) else {
        return false;
    };
    let Some(language) = rest.strip_suffix(PARSE_FAILURE_SUFFIX) else {
        return false;
    };
    SCRIPT_LANGUAGE_NAMES.contains(&language)
}

pub fn load(path: &str, outcome: Option<&Outcome>) -> Result<Option<ScriptSource>, String> {
    if matches!(outcome, Some(Outcome::Skipped(reason)) if reason == "generated file") && io::has_generated_header(path)
    {
        return Ok(None);
    }
    if let Some(Outcome::Unchecked(reason)) = outcome
        && is_parse_failure(reason)
    {
        return Err(SYNTAX_RECOVERY_REASON.to_string());
    }
    let raw = match std::fs::read(path) {
        Ok(raw) => raw,
        Err(error) => return Err(format!("clone extraction failed: {error}")),
    };
    if raw.is_empty() {
        return Ok(None);
    }
    let text = match String::from_utf8(raw) {
        Ok(text) => text,
        Err(error) => String::from_utf8_lossy(error.as_bytes()).into_owned(),
    };
    if is_generated(&text) {
        return Ok(None);
    }
    let Some(language) = Language::from_path(Path::new(path)) else {
        return Err("clone extraction has no JS/TS grammar for this path".to_string());
    };
    let tree = parse_source(path, language, &text)?;
    Ok(Some(ScriptSource { text, tree, language }))
}

fn parse_source(path: &str, language: Language, text: &str) -> Result<Tree, String> {
    if let Some(tree) = parse_tree(language, text.as_bytes())
        && !tree.root_node().has_error()
    {
        return Ok(tree);
    }
    let Ok(parsed) = parse_file(path.to_string(), text.to_string(), language, false) else {
        return Err("clone extraction failed: the parser returned no tree".to_string());
    };
    if parsed.root().has_error() {
        return Err(SYNTAX_RECOVERY_REASON.to_string());
    }
    Ok(parsed.tree)
}

pub fn collect_results<'p, 'o, T: Send>(
    paths: &[&'p str],
    outcomes: &'o FxHashMap<String, Outcome>,
    check_id: &str,
    per_path: impl Fn(&'p str, Option<&'o Outcome>) -> Result<T, String> + Sync,
) -> (Vec<(&'p str, T)>, Vec<Finding>) {
    if paths.is_empty() {
        return (Vec::new(), Vec::new());
    }
    let mut ordered: Vec<&str> = paths.to_vec();
    ordered.sort_unstable();
    let results: Vec<Result<T, String>> = ordered
        .par_iter()
        .map(|path| per_path(path, outcomes.get(*path)))
        .collect();
    split_results(ordered, results, check_id)
}

fn split_results<'p, T>(
    ordered: Vec<&'p str>,
    results: Vec<Result<T, String>>,
    check_id: &str,
) -> (Vec<(&'p str, T)>, Vec<Finding>) {
    let mut values = Vec::new();
    let mut failures = Vec::new();
    for (path, result) in ordered.into_iter().zip(results) {
        match result {
            Err(reason) => failures.push(Finding::verification(
                path.to_string(),
                1,
                check_id,
                Severity::Error,
                reason,
            )),
            Ok(value) => values.push((path, value)),
        }
    }
    (values, failures)
}
