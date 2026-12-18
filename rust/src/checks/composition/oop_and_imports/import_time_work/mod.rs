mod eagerness;
mod matching;
mod patterns;
mod rust;
mod rust_macro;
#[cfg(test)]
mod rust_tests;
mod scan;

use patterns::CHECK_ID;
use tree_sitter::Node;

use crate::checks::boundaries::execution_b::rust_safety::is_in_rust_test_scope;
use crate::checks::definitions::{CheckLanguages, FileCheck};
use crate::syntax::{ParsedFile, named_children};

pub use scan::check_import_time_work;

pub const CHECK: FileCheck = FileCheck {
    check_id: CHECK_ID,
    title: "Import-Time External Work",
    summary: concat!(
        "Known env, file, network, process, signal, dotenv, asyncio primitive, and output work in eager module expressions. ",
        "Python eager class expressions, JS/TS static fields, blocks and computed names, and Rust LazyLock, lazy_static! ",
        "and ctor initializers are included. Main guards, tests and recognized entrypoints are exempt."
    ),
    languages: CheckLanguages::All,
    run: check_import_time_work,
};

fn module_level(node: Node<'_>) -> bool {
    std::iter::successors(node.parent(), |parent| parent.parent())
        .all(|ancestor| matches!(ancestor.kind(), "source_file" | "declaration_list" | "mod_item"))
}

fn excluded_scope(parsed: &ParsedFile, node: Node<'_>) -> bool {
    if is_in_rust_test_scope(parsed, node) || in_tests_module(parsed, node) {
        return true;
    }
    std::iter::successors(Some(node), |parent| parent.parent()).any(|item| {
        matches!(
            item.kind(),
            "static_item" | "macro_invocation" | "macro_invocation_item"
        ) && test_attribute(parsed, item)
    })
}

fn test_attribute(parsed: &ParsedFile, item: Node<'_>) -> bool {
    attribute_nodes(item).into_iter().any(|attribute| {
        matches!(
            parsed.compact_text(Some(attribute)).as_ref(),
            "#[cfg(test)]" | "#![cfg(test)]"
        )
    })
}

fn attribute_nodes<'tree>(item: Node<'tree>) -> Vec<Node<'tree>> {
    let mut nodes: Vec<Node<'tree>> = named_children(item)
        .into_iter()
        .filter(|node| node.kind() == "attributes")
        .flat_map(named_children)
        .collect();
    let mut sibling = item.prev_sibling();
    while let Some(attribute) = sibling.filter(|node| node.kind() == "attribute_item") {
        nodes.push(attribute);
        sibling = attribute.prev_sibling();
    }
    nodes
}

fn in_tests_module(parsed: &ParsedFile, node: Node<'_>) -> bool {
    std::iter::successors(Some(node), |parent| parent.parent())
        .any(|item| item.kind() == "mod_item" && parsed.text_of(item.child_by_field_name("name")) == Some("tests"))
}
