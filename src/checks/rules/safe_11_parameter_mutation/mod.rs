mod python;
mod python_bindings;
mod scan;
mod script;
mod script_types;
#[cfg(test)]
mod tests;

use rustc_hash::{FxHashMap, FxHashSet};
use tree_sitter::Node;

use crate::checks::definitions::{CheckLanguages, FileCheck, FindingScope};
#[cfg(test)]
use crate::checks::rules::RustCoverage;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::{Language, ParsedFile, line_of};

const CHECK_ID: &str = "SAFE-11";
const MESSAGE: &str = "function '{function}' mutates its parameter '{parameter}' in place; return a new value, or move the change into a method of the object that owns this state";

pub const CHECK: FileCheck = FileCheck {
    check_id: CHECK_ID,
    anchor: FindingScope::Line,
    title: "Parameter Mutation",
    summary: concat!(
        "Public, undecorated Python module-level functions outside tests, never passed as a callback in their module, that write or delete an item of one of their parameters, or call an in-place method on a parameter annotated as a builtin mutable collection, without rebinding it first. ",
        "TS: public module-level functions and assigned arrows writing typed array, Map, Record, or inline object parameters, or calling known array/Map mutators, with no rebinding or callback use."
    ),
    languages: CheckLanguages::PythonAndTypeScript,
    run: check_parameter_mutation,
};

#[cfg(test)]
pub const RUST_COVERAGE: Option<RustCoverage> = None;

pub(super) type Mutations<'a> = Vec<(&'a str, Node<'a>)>;

#[derive(Default)]
pub(super) struct Params {
    pub(super) declared: FxHashSet<String>,
    pub(super) collections: FxHashSet<String>,
    pub(super) typed: FxHashMap<String, &'static str>,
}

pub(super) struct Facts {
    pub(super) python: bool,
    pub(super) candidate: fn(&ParsedFile) -> bool,
    pub(super) functions: for<'a> fn(&'a ParsedFile) -> Vec<(Node<'a>, &'a str)>,
    pub(super) parameters: fn(&ParsedFile, Node<'_>, &FxHashSet<&str>) -> Params,
    pub(super) mutation: for<'a> fn(&'a ParsedFile, Node<'_>, &Params) -> Option<&'a str>,
    pub(super) rebound: for<'a> fn(&'a ParsedFile, Node<'a>) -> FxHashSet<String>,
    pub(super) shadowed: Option<for<'a> fn(&'a ParsedFile) -> FxHashSet<&'a str>>,
    pub(super) scopes: &'static [&'static str],
    pub(super) scan_kinds: &'static [&'static str],
}

pub(super) fn mutation_finding(path: &str, node: Node<'_>, function: &str, parameter: &str) -> Finding {
    Finding::code(
        path,
        line_of(node),
        CHECK_ID,
        Severity::Warning,
        MESSAGE
            .replace("{function}", function)
            .replace("{parameter}", parameter),
    )
}

pub fn check_parameter_mutation(parsed: &ParsedFile) -> Vec<Finding> {
    match parsed.language {
        _ if parsed.is_test => Vec::new(),
        Language::Python => scan::check(parsed, &python::FACTS),
        Language::TypeScript | Language::Tsx => scan::check(parsed, &script::FACTS),
        _ => Vec::new(),
    }
}
