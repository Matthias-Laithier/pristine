use tree_sitter::Node;

use crate::files::is_non_production_rust_or_test_support_target;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::parsing::compact_str;
use crate::syntax::{COMMENT_KINDS, ParsedFile, is_in_rust_test_scope, line_of, named_children};

const NOOP_EXACT_NAMES: &[&str] = &["noop", "no_op", "nop", "do_nothing"];
const NOOP_PREFIXES: &[&str] = &["noop_", "no_op_", "nop_"];
const NOOP_SUFFIXES: &[&str] = &["_noop", "_no_op", "_nop"];
const NOOP_COMMENT_PHRASES: &[&str] = &[
    "no-op",
    "noop",
    "no op",
    "intentionally empty",
    "deliberately empty",
    "nothing to do",
    "do nothing",
];

fn is_comment_kind(kind: &str) -> bool {
    COMMENT_KINDS.contains(&kind) || kind == "doc_comment"
}

fn in_trait_or_trait_impl(node: Node<'_>) -> bool {
    let Some(list) = node.parent().filter(|parent| parent.kind() == "declaration_list") else {
        return false;
    };
    let Some(owner) = list.parent() else {
        return false;
    };
    owner.kind() == "trait_item" || (owner.kind() == "impl_item" && owner.child_by_field_name("trait").is_some())
}

fn is_cfg_shim_attribute(text: &str) -> bool {
    let compact = compact_str(text);
    let inner = compact
        .strip_prefix("#![")
        .or_else(|| compact.strip_prefix("#["))
        .and_then(|rest| rest.strip_suffix(']'));
    let Some(cfg) = inner.and_then(|value| value.strip_prefix("cfg(").and_then(|rest| rest.strip_suffix(')'))) else {
        return false;
    };
    cfg != "not(test)"
}

fn container_has_inner_cfg_shim(parsed: &ParsedFile, container: Node<'_>) -> bool {
    named_children(container)
        .into_iter()
        .filter(|child| child.kind() == "inner_attribute_item")
        .any(|attr| is_cfg_shim_attribute(parsed.node_text(attr)))
}

fn item_has_cfg_shim(parsed: &ParsedFile, item: Node<'_>) -> bool {
    let mut sibling = item.prev_named_sibling();
    while let Some(previous) = sibling {
        let kind = previous.kind();
        if kind == "attribute_item" && is_cfg_shim_attribute(parsed.node_text(previous)) {
            return true;
        }
        if kind != "attribute_item" && !is_comment_kind(kind) {
            break;
        }
        sibling = previous.prev_named_sibling();
    }
    false
}

fn in_cfg_shim_scope(parsed: &ParsedFile, node: Node<'_>) -> bool {
    if item_has_cfg_shim(parsed, node) || container_has_inner_cfg_shim(parsed, parsed.root()) {
        return true;
    }
    std::iter::successors(node.parent(), |current| current.parent())
        .filter(|current| matches!(current.kind(), "mod_item" | "impl_item"))
        .any(|owner| {
            item_has_cfg_shim(parsed, owner)
                || owner
                    .child_by_field_name("body")
                    .is_some_and(|body| container_has_inner_cfg_shim(parsed, body))
        })
}

fn is_intentional_noop_name(name: &str) -> bool {
    let normalized = name.trim_start_matches("r#").to_ascii_lowercase();
    NOOP_EXACT_NAMES.contains(&normalized.as_str())
        || NOOP_PREFIXES.iter().any(|prefix| normalized.starts_with(prefix))
        || NOOP_SUFFIXES.iter().any(|suffix| normalized.ends_with(suffix))
}

fn is_intentional_noop_comment(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    if lower.contains("todo") || lower.contains("fixme") {
        return false;
    }
    NOOP_COMMENT_PHRASES.iter().any(|phrase| lower.contains(phrase))
}

fn has_preceding_noop_doc(parsed: &ParsedFile, item: Node<'_>) -> bool {
    let mut sibling = item.prev_named_sibling();
    while let Some(previous) = sibling {
        let kind = previous.kind();
        let text = parsed.node_text(previous);
        if is_comment_kind(kind) && is_intentional_noop_comment(text) {
            return true;
        }
        if kind == "attribute_item" && compact_str(text).starts_with("#[doc") && is_intentional_noop_comment(text) {
            return true;
        }
        if kind != "attribute_item" && !is_comment_kind(kind) {
            break;
        }
        sibling = previous.prev_named_sibling();
    }
    false
}

fn is_empty_rust_body(parsed: &ParsedFile, node: Node<'_>) -> bool {
    let Some(body) = node.child_by_field_name("body").filter(|body| body.kind() == "block") else {
        return false;
    };
    if body.named_child_count() == 0 {
        return true;
    }
    let mut cursor = body.walk();
    body.named_children(&mut cursor)
        .all(|child| is_comment_kind(child.kind()) && !is_intentional_noop_comment(parsed.node_text(child)))
}

fn function_name<'a>(parsed: &'a ParsedFile, node: Node<'_>) -> &'a str {
    node.child_by_field_name("name")
        .map(|name| parsed.node_text(name))
        .filter(|name| !name.is_empty())
        .unwrap_or("<anonymous>")
}

pub(super) fn applies(parsed: &ParsedFile) -> bool {
    !parsed.is_test && !is_non_production_rust_or_test_support_target(parsed.pure_path())
}

pub(super) fn empty_body_finding(parsed: &ParsedFile, node: Node<'_>) -> Option<Finding> {
    if !is_empty_rust_body(parsed, node) {
        return None;
    }
    let name = function_name(parsed, node);
    if is_intentional_noop_name(name)
        || is_in_rust_test_scope(parsed, node)
        || in_trait_or_trait_impl(node)
        || in_cfg_shim_scope(parsed, node)
        || has_preceding_noop_doc(parsed, node)
    {
        return None;
    }
    let message = format!("function '{name}' has an empty body; implement the body or remove the unused definition");
    Some(Finding::code(
        &parsed.path,
        line_of(node),
        "STR-21",
        Severity::Error,
        message,
    ))
}
