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

use super::super::python_dump::text_of;
use super::compare::{Ecosystem, suffix_ecosystem};
use super::is_skipped;
use super::{ExtractedType, MIN_FIELDS};

const STRUCT_ITEM: &str = "struct_item";
const ATTRIBUTE_ITEM: &str = "attribute_item";
const COMMENT_KINDS: &[&str] = &["line_comment", "block_comment"];
const TEST_MODULES: &[&str] = &["test", "tests"];

static RUST_STRUCT: LazyLock<memmem::Finder<'static>> = LazyLock::new(|| memmem::Finder::new("struct"));

fn is_cfg_test(text: &str, node: Node<'_>) -> bool {
    crate::syntax::is_rust_cfg_test_attribute(text_of(text, node))
}

fn is_test_module(text: &str, node: Node<'_>) -> bool {
    node.kind() == "mod_item"
        && node
            .child_by_field_name("name")
            .is_some_and(|name| TEST_MODULES.contains(&text_of(text, name)))
}

fn has_inner_cfg_test(text: &str, node: Node<'_>) -> bool {
    if !matches!(node.kind(), "source_file" | "declaration_list" | "block") {
        return false;
    }
    let mut cursor = node.walk();
    node.named_children(&mut cursor)
        .any(|child| child.kind() == "inner_attribute_item" && is_cfg_test(text, child))
}

fn rust_struct(text: &str, item: Node<'_>) -> Option<ExtractedType> {
    let body = item.child_by_field_name("body")?;
    if body.kind() != "field_declaration_list" {
        return None;
    }
    let mut cursor = body.walk();
    let fields: BTreeSet<String> = body
        .named_children(&mut cursor)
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

fn visit_child(text: &str, child: Node<'_>, kind: &str, has_inner: bool, extracted: &mut Vec<ExtractedType>) {
    if kind == STRUCT_ITEM {
        if let Some(record) = rust_struct(text, child) {
            extracted.push(record);
        }
        return;
    }
    if child.named_child_count() > 0 && RUST_STRUCT.find(text[child.byte_range()].as_bytes()).is_some() {
        collect_structs(text, child, has_inner, extracted);
    }
}

fn collect_structs(text: &str, node: Node<'_>, has_inner: bool, extracted: &mut Vec<ExtractedType>) {
    if has_inner && has_inner_cfg_test(text, node) {
        return;
    }
    let mut cursor = node.walk();
    let mut pending_cfg_test = false;
    for child in node.named_children(&mut cursor) {
        let kind = child.kind();
        if kind == ATTRIBUTE_ITEM {
            pending_cfg_test |= is_cfg_test(text, child);
            continue;
        }
        if COMMENT_KINDS.contains(&kind) {
            continue;
        }
        let tested = pending_cfg_test;
        pending_cfg_test = false;
        if !tested && !is_test_module(text, child) {
            visit_child(text, child, kind, has_inner, extracted);
        }
    }
}

pub(super) fn extract_rust_tree(text: &str, tree: &Tree) -> Vec<ExtractedType> {
    if RUST_STRUCT.find(text.as_bytes()).is_none() {
        return Vec::new();
    }
    let mut extracted = Vec::new();
    collect_structs(text, tree.root_node(), text.contains("#!["), &mut extracted);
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

pub(crate) fn rust_candidates(paths: &[String], outcomes: &FxHashMap<String, Outcome>) -> Vec<String> {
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
