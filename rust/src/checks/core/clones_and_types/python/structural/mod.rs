mod emit;
mod emitter;
mod names;
mod qualify;
mod scope;

use rayon::prelude::*;
use rustc_hash::FxHashMap;
use tree_sitter::Node;

use super::super::io::{self, RUST_SUFFIX};
use super::super::python_dump::{DECORATED_KIND, FUNCTION_KIND, walk_functions};
use super::super::rust;
use super::super::structural::{StructuralBody, decode_records, group_structural_clones};
use crate::files::classification::is_generated;
use crate::imports::python_statements::parse_python_ast;
use crate::imports::repository::files::path_suffix;
use crate::reports::outcomes::{CloneBlockRecord, Outcome};
use crate::syntax::ParsedFile;
use emitter::{PyEmitter, python_symbols};
use qualify::walkable;

pub fn extract_python_structural_blocks(parsed: &ParsedFile) -> Vec<CloneBlockRecord> {
    let mut emitter = PyEmitter::new(&parsed.text, python_symbols(parsed.root()));
    let mut statements = Vec::new();
    parsed
        .nodes_of(&[FUNCTION_KIND])
        .into_iter()
        .filter(|definition| walkable(&parsed.text, *definition))
        .filter_map(|definition| {
            let wrapper = definition.parent().filter(|parent| parent.kind() == DECORATED_KIND);
            emitter.record(definition, wrapper, &mut statements)
        })
        .collect()
}

pub(crate) fn records_from_tree(text: &str, root: Node<'_>) -> Vec<CloneBlockRecord> {
    let mut emitter = PyEmitter::new(text, python_symbols(root));
    let mut statements = Vec::new();
    walk_functions(text, root, None)
        .into_iter()
        .filter_map(|function| emitter.record(function.definition, function.wrapper, &mut statements))
        .collect()
}

pub fn structural_groups(paths: &[&str], outcomes: &FxHashMap<String, Outcome>) -> Vec<Vec<StructuralBody>> {
    if paths.is_empty() {
        return Vec::new();
    }
    let found: Vec<Vec<StructuralBody>> = paths
        .par_iter()
        .map(|path| match outcomes.get(*path) {
            Some(Outcome::Checked(checked)) => decode_records(path, &checked.structural_blocks),
            _ => uninspected(path),
        })
        .collect();
    group_structural_clones(found.into_iter().flatten().collect())
}

fn uninspected(path: &str) -> Vec<StructuralBody> {
    let Some(text) = io::read_text(path) else {
        return Vec::new();
    };
    if is_generated(&text) {
        return Vec::new();
    }
    if path_suffix(path) == RUST_SUFFIX {
        return rust::structural_bodies(path, &text);
    }
    if !text.contains("def ") {
        return Vec::new();
    }
    match parse_python_ast(&text) {
        Some(tree) => decode_records(path, &records_from_tree(&text, tree.root_node())),
        None => Vec::new(),
    }
}
