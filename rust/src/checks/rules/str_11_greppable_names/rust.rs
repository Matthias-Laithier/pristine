use tree_sitter::Node;

use crate::reports::findings::Finding;
use crate::syntax::parsing::compact_str;
use crate::syntax::{ParsedFile, is_in_rust_test_scope, named_children};

use super::wildcard_finding;

fn enclosing_use_declaration(node: Node<'_>) -> Option<Node<'_>> {
    std::iter::successors(node.parent(), |item| item.parent()).find(|item| item.kind() == "use_declaration")
}

fn is_public_use_reexport(parsed: &ParsedFile, node: Node<'_>) -> bool {
    enclosing_use_declaration(node)
        .and_then(|decl| {
            named_children(decl)
                .into_iter()
                .find(|child| child.kind() == "visibility_modifier")
        })
        .is_some_and(|vis| compact_str(parsed.node_text(vis)) == "pub")
}

fn scoped_list_path(parsed: &ParsedFile, node: Node<'_>) -> Option<String> {
    (node.kind() == "scoped_use_list")
        .then(|| node.child_by_field_name("path"))
        .flatten()
        .map(|path| compact_str(parsed.node_text(path)).into_owned())
        .filter(|compact| !compact.is_empty())
}

fn full_wildcard_path(parsed: &ParsedFile, node: Node<'_>) -> String {
    let stop_id = enclosing_use_declaration(node).map(|decl| decl.id());
    let mut segments: Vec<String> = std::iter::successors(node.parent(), |item| item.parent())
        .take_while(|item| Some(item.id()) != stop_id)
        .filter_map(|item| scoped_list_path(parsed, item))
        .collect();
    segments.reverse();
    let leaf = compact_str(parsed.node_text(node));
    if !leaf.is_empty() {
        segments.push(leaf.into_owned());
    }
    segments.join("::")
}

fn rust_prelude_wildcard(path: &str) -> bool {
    let trimmed = path.strip_prefix("::").unwrap_or(path);
    trimmed == "prelude::*" || trimmed.ends_with("::prelude::*")
}

pub(super) fn rust_wildcard_finding(parsed: &ParsedFile, node: Node<'_>) -> Option<Finding> {
    let flagged = !is_in_rust_test_scope(parsed, node)
        && !is_public_use_reexport(parsed, node)
        && !rust_prelude_wildcard(&full_wildcard_path(parsed, node));
    flagged.then(|| wildcard_finding(parsed, node))
}
