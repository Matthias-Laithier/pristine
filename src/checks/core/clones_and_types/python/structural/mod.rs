mod emit;
mod emitter;
mod names;
mod qualify;
mod scope;
mod shapes;

use rayon::prelude::*;
use rustc_hash::FxHashMap;
use tree_sitter::Node;

use super::super::io::source::{self as io, RUST_SUFFIX};
use super::super::python_dump::{DECORATED_KIND, FUNCTION_KIND, dump_statements_into, text_of, walk_functions};
use super::super::rust;
use super::super::structural::{StructuralBody, decode_records, group_structural_clones, sha256_hex};
use super::clone::{MINIMUM_STATEMENTS, encode_clone_record, is_long_python_body};
use super::exempt_decorator;
use crate::files::classification::is_generated;
use crate::imports::python_statements::parse_python_ast;
use crate::imports::repository::files::path_suffix;
use crate::reports::outcomes::{CloneBlockRecord, Outcome};
use crate::syntax::ParsedFile;
use emitter::{PyEmitter, python_symbols};
use qualify::{collect_statements, qualifies_complexity, walkable};

pub fn extract_python_blocks(
    parsed: &ParsedFile,
    need_clones: bool,
    need_structural: bool,
) -> (Vec<CloneBlockRecord>, Vec<CloneBlockRecord>) {
    if !need_clones && !need_structural {
        return (Vec::new(), Vec::new());
    }
    if !need_structural || parsed.root().has_error() {
        let py_blocks = if need_clones {
            super::clone::extract_python_clone_blocks_with_tree(parsed)
        } else {
            Vec::new()
        };
        return (py_blocks, Vec::new());
    }
    let functions = walkable_functions(parsed);
    if functions.is_empty() {
        return (Vec::new(), Vec::new());
    }
    let text = &parsed.text;
    let symbols = python_symbols(parsed.root());
    let mut state = BlockState::new(text, symbols, need_clones, need_structural);
    for (definition, wrapper) in functions {
        state.visit(definition, wrapper);
    }
    (state.py_blocks, state.structural_blocks)
}

fn walkable_functions(parsed: &ParsedFile) -> Vec<(Node<'_>, Option<Node<'_>>)> {
    let text = &parsed.text;
    if !parsed.has_kind(FUNCTION_KIND) {
        return Vec::new();
    }
    parsed
        .nodes_of(&[FUNCTION_KIND])
        .into_iter()
        .filter(|definition| walkable(text, *definition))
        .map(|definition| {
            (
                definition,
                definition.parent().filter(|parent| parent.kind() == DECORATED_KIND),
            )
        })
        .collect()
}

struct BlockState<'a> {
    text: &'a str,
    symbols: emitter::Symbols,
    need_clones: bool,
    emitter: Option<PyEmitter<'a>>,
    statements: Vec<Node<'a>>,
    dump_buf: String,
    py_blocks: Vec<CloneBlockRecord>,
    structural_blocks: Vec<CloneBlockRecord>,
}

impl<'a> BlockState<'a> {
    fn new(text: &'a str, symbols: emitter::Symbols, need_clones: bool, need_structural: bool) -> Self {
        Self {
            text,
            symbols,
            need_clones,
            emitter: need_structural.then(|| PyEmitter::new(text, symbols)),
            statements: Vec::new(),
            dump_buf: String::new(),
            py_blocks: Vec::new(),
            structural_blocks: Vec::new(),
        }
    }

    fn visit(&mut self, definition: Node<'a>, wrapper: Option<Node<'a>>) {
        if exempt_decorator(self.text, wrapper) {
            return;
        }
        let Some(name_node) = definition.child_by_field_name("name") else {
            return;
        };
        self.statements.clear();
        collect_statements(self.text, definition, &mut self.statements, self.symbols);
        let name = text_of(self.text, name_node);
        let line = definition.start_position().row + 1;
        let exact_hash = self.record_clone(name, line);
        self.record_structural(definition, name, line, exact_hash.as_deref());
    }

    fn record_clone(&mut self, name: &str, line: usize) -> Option<String> {
        if !self.need_clones || !is_long_python_body(&self.statements, MINIMUM_STATEMENTS) {
            return None;
        }
        self.dump_buf.clear();
        dump_statements_into(self.text, &self.statements, &mut self.dump_buf);
        let hash = sha256_hex(self.dump_buf.as_bytes());
        self.py_blocks.push((line, encode_clone_record(&hash, &hash, name)));
        Some(hash)
    }

    fn record_structural(&mut self, definition: Node<'a>, name: &str, line: usize, exact_hash: Option<&str>) {
        let Some(emitter) = self.emitter.as_mut() else {
            return;
        };
        if !qualifies_complexity(&self.statements) {
            return;
        }
        self.structural_blocks.push(emitter.record_prepared(
            definition,
            name,
            line,
            &self.statements,
            exact_hash,
            &mut self.dump_buf,
        ));
    }
}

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
