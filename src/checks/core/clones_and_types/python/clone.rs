use std::borrow::Cow;

use rayon::prelude::*;
use rustc_hash::FxHashMap;
use tree_sitter::Node;

use crate::files::classification::is_generated;
use crate::imports::python_statements::parse_python_ast;
use crate::reports::outcomes::{CloneBlockRecord, Outcome};
use crate::syntax::ParsedFile;

use super::super::io::source as io;
use super::super::python_dump::{FunctionRef, body_statements, dump_statements, text_of, walk_functions};
use super::super::structural::{FunctionBody, sha256_hex};
use super::exempt_decorator;

pub const MINIMUM_STATEMENTS: usize = 6;
const RECORD_PREFIX: &str = "py-clone-v2\u{1f}";
const RECORD_SEPARATOR: char = '\u{1f}';

pub struct DecodedCloneRecord<'a> {
    pub key: &'a str,
    pub hash: &'a str,
    pub name: &'a str,
}

pub fn decode_clone_record(record: &str) -> Option<DecodedCloneRecord<'_>> {
    let rest = record.strip_prefix(RECORD_PREFIX)?;
    let (hash, rest) = rest.split_once(RECORD_SEPARATOR)?;
    let (name, key) = rest.split_once(RECORD_SEPARATOR)?;
    Some(DecodedCloneRecord { key, hash, name })
}

pub(super) fn encode_clone_record(key: &str, hash: &str, name: &str) -> String {
    format!("{RECORD_PREFIX}{hash}{RECORD_SEPARATOR}{name}{RECORD_SEPARATOR}{key}")
}

pub fn extract_python_clone_blocks(text: &str) -> Vec<CloneBlockRecord> {
    let Some(tree) = parse_python_ast(text) else {
        return Vec::new();
    };
    clone_records(text, tree.root_node())
}

pub fn extract_python_clone_blocks_with_tree(parsed: &ParsedFile) -> Vec<CloneBlockRecord> {
    clone_records(&parsed.text, parsed.root())
}

fn clone_records(text: &str, root: Node<'_>) -> Vec<CloneBlockRecord> {
    walk_functions(text, root, None)
        .into_iter()
        .filter_map(|function| clone_record(text, function))
        .collect()
}

fn clone_record(text: &str, function: FunctionRef<'_>) -> Option<CloneBlockRecord> {
    let definition = function.definition;
    if exempt_decorator(text, function.wrapper) {
        return None;
    }
    let statements = body_statements(text, definition);
    if !is_long_python_body(&statements, MINIMUM_STATEMENTS) {
        return None;
    }
    let name = text_of(text, definition.child_by_field_name("name")?);
    let hash = sha256_hex(dump_statements(text, &statements).as_bytes());
    Some((
        definition.start_position().row + 1,
        encode_clone_record(&hash, &hash, name),
    ))
}

pub(super) fn is_long_python_body(statements: &[Node<'_>], minimum: usize) -> bool {
    let mut remaining = minimum;
    let mut pending: Vec<(Node<'_>, bool)> = statements.iter().map(|node| (*node, true)).collect();
    while let Some((node, statement)) = pending.pop() {
        if statement {
            remaining = remaining.saturating_sub(1);
        }
        if statement && remaining == 0 {
            return true;
        }
        let block = node.kind() == "block";
        super::super::python_dump::for_each_named_child(node, |child| push_statement_child(block, child, &mut pending));
    }
    false
}

fn push_statement_child<'a>(block: bool, child: Node<'a>, pending: &mut Vec<(Node<'a>, bool)>) {
    if !block {
        pending.push((child, false));
    } else if !matches!(child.kind(), "comment" | "case_clause") {
        pending.push((child, true));
    }
}

type Harvest<'h> = Vec<(&'h str, Cow<'h, [CloneBlockRecord]>)>;

pub fn clone_groups(paths: &[&str], outcomes: &FxHashMap<String, Outcome>) -> Vec<Vec<FunctionBody>> {
    if paths.is_empty() {
        return Vec::new();
    }
    let mut ordered: Vec<&str> = paths.to_vec();
    ordered.sort_unstable();
    let harvested = harvest(&ordered, outcomes);
    let mut candidates = Vec::new();
    for (path, records) in &harvested {
        candidates.extend(
            records
                .iter()
                .filter_map(|(line, record)| candidate(path, *line, record)),
        );
    }
    group_bodies(candidates)
}

fn candidate<'r>(path: &str, line: usize, record: &'r str) -> Option<(&'r str, FunctionBody)> {
    let decoded = decode_clone_record(record)?;
    let body = FunctionBody {
        path: path.to_string(),
        line,
        name: decoded.name.to_string(),
        shape: decoded.hash.to_string(),
    };
    Some((decoded.key, body))
}

fn harvest<'a>(paths: &[&'a str], outcomes: &'a FxHashMap<String, Outcome>) -> Harvest<'a> {
    paths
        .par_iter()
        .map(|path| (*path, blocks_for(path, outcomes)))
        .collect()
}

fn blocks_for<'a>(path: &str, outcomes: &'a FxHashMap<String, Outcome>) -> Cow<'a, [CloneBlockRecord]> {
    match outcomes.get(path) {
        Some(Outcome::Checked(checked)) => Cow::Borrowed(checked.py_blocks.as_slice()),
        Some(Outcome::Skipped(reason)) if reason == "generated file" && io::has_generated_header(path) => {
            Cow::Borrowed(&[])
        }
        _ => match io::read_text(path) {
            Some(text) if !is_generated(&text) => Cow::Owned(extract_python_clone_blocks(&text)),
            _ => Cow::Borrowed(&[]),
        },
    }
}

fn group_bodies(mut candidates: Vec<(&str, FunctionBody)>) -> Vec<Vec<FunctionBody>> {
    candidates.sort_by(|left, right| (left.1.path.as_str(), left.1.line).cmp(&(right.1.path.as_str(), right.1.line)));
    let mut groups: Vec<Vec<FunctionBody>> = Vec::new();
    let mut index: FxHashMap<(&str, String), usize> = FxHashMap::default();
    for (key, body) in candidates {
        let group_key = (key, body.shape.clone());
        let slot = *index.entry(group_key).or_insert_with(|| {
            groups.push(Vec::new());
            groups.len() - 1
        });
        groups[slot].push(body);
    }
    groups.into_iter().filter(|members| members.len() > 1).collect()
}
