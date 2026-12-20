mod eagerness;
mod matching;
mod patterns;
mod rust;
mod rust_calls;
mod rust_macro;
#[cfg(test)]
mod rust_tests;
mod scan;
#[cfg(test)]
mod tests;

use patterns::CHECK_ID;
use tree_sitter::Node;

use crate::checks::definitions::{CheckLanguages, FileCheck, FindingScope};
#[cfg(test)]
use crate::checks::rules::RustCoverage;
use crate::syntax::{ParsedFile, named_children};

pub use scan::check_import_time_work;

pub const CHECK: FileCheck = FileCheck {
    check_id: CHECK_ID,
    anchor: FindingScope::Line,
    title: "Import-Time External Work",
    summary: concat!(
        "Known env, file, network, process, signal, dotenv, asyncio primitive, and output work in eager module expressions. ",
        "Python eager class expressions, JS/TS static fields, blocks and computed names, and Rust LazyLock, lazy_static! ",
        "and ctor initializers are included. Main guards, tests and recognized entrypoints are exempt."
    ),
    languages: CheckLanguages::All,
    run: check_import_time_work,
};

#[cfg(test)]
pub const RUST_COVERAGE: Option<RustCoverage> = Some(RustCoverage::production(
    "src/eager.rs",
    "use std::net::TcpStream;\nuse std::sync::LazyLock;\nstatic CONN: LazyLock<TcpStream> = LazyLock::new(|| TcpStream::connect(\"127.0.0.1:8080\").unwrap());\n",
));

fn push_module_children<'tree>(node: Node<'tree>, stack: &mut Vec<Node<'tree>>, items: &mut Vec<Node<'tree>>) {
    for child in named_children(node) {
        if matches!(child.kind(), "mod_item" | "declaration_list") {
            stack.push(child);
        } else {
            items.push(child);
        }
    }
}

fn module_items<'tree>(root: Node<'tree>) -> Vec<Node<'tree>> {
    let mut items = Vec::new();
    let mut stack = vec![root];
    while let Some(node) = stack.pop() {
        push_module_children(node, &mut stack, &mut items);
    }
    items
}

fn excluded_scope(parsed: &ParsedFile, node: Node<'_>) -> bool {
    parsed.rust_semantics().in_test_scope(parsed, node)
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
