use tree_sitter::Node;

use super::finding;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::ParsedFile;
use crate::syntax::parsing::{compact_str, subtree_nodes};

const LOOKUP_FIX: &str = "name the target literally, or map each value to its target in a dict literal (STR-8)";
const ATTR_LOOKUP_TOKENS: &[&str] = &["getattr", "setattr", "hasattr", "delattr"];
pub(super) const PYTHON_CALLEE_KINDS: &[&str] = &["identifier", "attribute"];
pub(super) const SCRIPT_CALLEE_KINDS: &[&str] = &["import", "identifier", "member_expression"];

fn lookup_position(callee: &str) -> Option<usize> {
    match callee {
        "getattr" | "setattr" | "hasattr" | "delattr" => Some(1),
        "importlib.import_module" | "import_module" | "__import__" | "import" => Some(0),
        _ => None,
    }
}

fn has_named_kind(node: Node<'_>, kinds: &[&str]) -> bool {
    let mut cursor = node.walk();
    node.named_children(&mut cursor)
        .any(|child| kinds.contains(&child.kind()))
}

fn is_built_string(node: Node<'_>) -> bool {
    if node.kind() == "string" {
        return has_named_kind(node, &["interpolation"]);
    }
    if node.kind() == "template_string" {
        return has_named_kind(node, &["template_substitution"]);
    }
    if !matches!(node.kind(), "binary_operator" | "binary_expression") {
        return false;
    }
    let is_text = has_named_kind(node, &["string", "template_string"]);
    let is_concat = (0..node.child_count()).any(|index| {
        node.child(index)
            .is_some_and(|child| !child.is_named() && child.kind() == "+")
    });
    is_concat && is_text
}

fn loads_data(text: &str, target: Node<'_>) -> bool {
    subtree_nodes(target).iter().any(|child| {
        matches!(child.kind(), "string_content" | "string_fragment")
            && crate::syntax::node_text(text, *child).contains(".json")
    })
}

pub(super) fn lookup_finding(parsed: &ParsedFile, node: Node<'_>, callee: &str, position: usize) -> Option<Finding> {
    let arguments = node.child_by_field_name("arguments")?;
    let target = arguments.named_child(position as u32)?;
    if !is_built_string(target) || (callee == "import" && loads_data(&parsed.text, target)) {
        return None;
    }
    let message = format!("'{callee}' looks up a name built at runtime, which no search can find; {LOOKUP_FIX}");
    Some(finding(parsed, node, Severity::Warning, message))
}

pub(super) fn call_lookup(parsed: &ParsedFile, node: Node<'_>, callee_kinds: &[&str]) -> Option<Finding> {
    let function = node.child_by_field_name("function")?;
    if !callee_kinds.contains(&function.kind()) {
        return None;
    }
    let callee = compact_str(parsed.node_text(function));
    let position = lookup_position(callee.as_ref())?;
    lookup_finding(parsed, node, callee.as_ref(), position)
}

pub(super) fn has_lookup_token(text: &str) -> bool {
    (text.contains("attr") && ATTR_LOOKUP_TOKENS.iter().any(|token| text.contains(token)))
        || (text.contains("import_") && (text.contains("import_module") || text.contains("__import__")))
}

pub(super) fn has_built_string_hint(text: &str, is_python: bool) -> bool {
    text.contains('+')
        || if is_python {
            text.contains('{')
        } else {
            text.contains("${")
        }
}
