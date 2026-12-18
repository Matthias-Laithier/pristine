use std::collections::BTreeSet;
use std::path::Path;
use std::sync::LazyLock;

use memchr::memmem;
use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};
use tree_sitter::{Node, Tree};

use crate::imports::edges::cwd_realpath;
use crate::imports::repository::files::list_repository_files;
use crate::imports::repository::roots::{RootCaches, project_scope_root_str_with};
use crate::reports::outcomes::Outcome;
use crate::syntax::{Language, parse_tree};

use super::super::python_dump::{named_children, text_of};
use super::compare::{Ecosystem, suffix_ecosystem};
use super::is_skipped;
use super::{ExtractedType, MIN_FIELDS};

const STRUCT_ITEM: &str = "struct_item";
const ATTRIBUTE_ITEM: &str = "attribute_item";
const COMMENT_KINDS: &[&str] = &["line_comment", "block_comment"];
const TEST_MODULES: &[&str] = &["test", "tests"];

static RUST_STRUCT: LazyLock<memmem::Finder<'static>> = LazyLock::new(|| memmem::Finder::new("struct"));

fn is_cfg_test(text: &str, node: Node<'_>) -> bool {
    let compact: String = text_of(text, node)
        .chars()
        .filter(|character| !character.is_whitespace())
        .collect();
    matches!(
        compact.as_str(),
        "#[cfg(test)]" | "#![cfg(test)]" | "#[cfg(all(test))]" | "#![cfg(all(test))]"
    ) || compact.starts_with("#[cfg(all(test,")
        || compact.starts_with("#![cfg(all(test,")
}

fn previous_cfg_state(text: &str, node: Node<'_>) -> Option<bool> {
    match node.kind() {
        ATTRIBUTE_ITEM if is_cfg_test(text, node) => Some(true),
        ATTRIBUTE_ITEM => None,
        kind if COMMENT_KINDS.contains(&kind) => None,
        _ => Some(false),
    }
}

fn cfg_test_before(text: &str, children: &[Node<'_>], index: usize) -> bool {
    (0..index)
        .rev()
        .find_map(|position| previous_cfg_state(text, children[position]))
        .unwrap_or(false)
}

fn is_test_module(text: &str, node: Node<'_>) -> bool {
    node.kind() == "mod_item"
        && node
            .child_by_field_name("name")
            .is_some_and(|name| TEST_MODULES.contains(&text_of(text, name)))
}

fn rust_struct(text: &str, item: Node<'_>) -> Option<ExtractedType> {
    let body = item.child_by_field_name("body")?;
    if body.kind() != "field_declaration_list" {
        return None;
    }
    let fields: BTreeSet<String> = named_children(body)
        .into_iter()
        .filter(|field| field.kind() == "field_declaration")
        .filter_map(|field| field.child_by_field_name("name"))
        .map(|name| text_of(text, name).to_string())
        .collect();
    if fields.len() < MIN_FIELDS {
        return None;
    }
    Some(ExtractedType {
        name: text_of(text, item.child_by_field_name("name")?).to_string(),
        line: item.start_position().row + 1,
        fields,
        bases: BTreeSet::new(),
    })
}

fn push_children<'a>(text: &str, node: Node<'a>, in_tests: bool, pending: &mut Vec<(Node<'a>, bool)>) {
    let children = named_children(node);
    let module_test = children
        .iter()
        .any(|child| child.kind() == "inner_attribute_item" && is_cfg_test(text, *child));
    for (index, child) in children.iter().enumerate().rev() {
        let tested = in_tests || module_test || is_test_module(text, *child) || cfg_test_before(text, &children, index);
        pending.push((*child, tested));
    }
}

pub(super) fn extract_rust_tree(text: &str, tree: &Tree) -> Vec<ExtractedType> {
    if RUST_STRUCT.find(text.as_bytes()).is_none() {
        return Vec::new();
    }
    let mut extracted = Vec::new();
    let mut pending = vec![(tree.root_node(), false)];
    while let Some((node, in_tests)) = pending.pop() {
        if node.kind() == STRUCT_ITEM
            && !in_tests
            && let Some(record) = rust_struct(text, node)
        {
            extracted.push(record);
        }
        push_children(text, node, in_tests, &mut pending);
    }
    extracted
}

pub fn extract_rust_types(text: &str) -> Vec<ExtractedType> {
    if RUST_STRUCT.find(text.as_bytes()).is_none() {
        return Vec::new();
    }
    let Some(tree) = parse_tree(Language::Rust, text.as_bytes()) else {
        return Vec::new();
    };
    extract_rust_tree(text, &tree)
}

pub(super) fn rust_candidates(paths: &[String], outcomes: &FxHashMap<String, Outcome>) -> Vec<String> {
    let rust_paths: Vec<&String> = paths
        .iter()
        .filter(|path| suffix_ecosystem(path) == Some(Ecosystem::Rust) && !is_skipped(outcomes, path))
        .collect();
    if rust_paths.is_empty() {
        return Vec::new();
    }
    let current = cwd_realpath();
    let mut caches = RootCaches::default();
    let roots: FxHashSet<String> = directories_of(&rust_paths, &current)
        .into_iter()
        .filter_map(|directory| project_scope_root_str_with(&directory, Some(&mut caches)))
        .collect();
    let mut rust: Vec<String> = roots
        .into_iter()
        .flat_map(|root| list_repository_files(Path::new(&root), &current, Some(&[".rs"])).files)
        .collect();
    rust.extend(rust_paths.into_iter().cloned());
    rust.sort_unstable();
    rust.dedup();
    rust
}

fn directories_of(paths: &[&String], current: &str) -> FxHashSet<String> {
    let base = current.trim_end_matches('/');
    paths
        .par_iter()
        .map(|path| {
            let folder = path.rsplit_once('/').map_or("", |(folder, _)| folder);
            if folder.starts_with('/') {
                folder.to_string()
            } else if folder.is_empty() {
                current.to_string()
            } else {
                format!("{base}/{folder}")
            }
        })
        .collect()
}
