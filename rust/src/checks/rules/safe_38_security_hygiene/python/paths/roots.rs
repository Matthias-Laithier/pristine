use std::collections::HashMap;

use rustc_hash::FxHashSet;
use tree_sitter::Node;

use super::PATH_CTORS;
use crate::syntax::ParsedFile;
use crate::syntax::calls::callee_of;
use crate::syntax::python_calls::qualified_callee;

pub(super) fn is_path_root(
    parsed: &ParsedFile,
    node: Option<Node<'_>>,
    path_vars: &FxHashSet<String>,
    bindings: &HashMap<String, String>,
) -> bool {
    let Some(node) = node else {
        return false;
    };
    if node.kind() == "call" {
        let callee = callee_of(&parsed.text, node);
        return PATH_CTORS.contains(&callee.as_ref())
            || qualified_callee(&callee, bindings).is_some_and(|qualified| PATH_CTORS.contains(&qualified.as_str()));
    }
    if node.kind() == "identifier" {
        return path_vars.contains(parsed.node_text(node));
    }
    node.kind() == "binary_operator"
        && parsed.text_of(node.child_by_field_name("operator")) == Some("/")
        && is_path_root(parsed, node.child_by_field_name("left"), path_vars, bindings)
}
