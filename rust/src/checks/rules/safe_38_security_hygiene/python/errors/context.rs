use std::collections::HashMap;
use std::sync::LazyLock;

use regex::Regex;
use tree_sitter::Node;

use crate::syntax::calls::callee_of;
use crate::syntax::parsing::subtree_nodes;
use crate::syntax::python_calls::{keyword_values, positional_arguments, qualified_callee};
use crate::syntax::{ParsedFile, named_children};

const BROAD_EXCEPTIONS: &[&str] = &["Exception", "BaseException"];
const HTTP_5XX_MIN: u32 = 500;
const HTTP_5XX_MAX: u32 = 599;
static HTTP_5XX_CONST_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"^HTTP_5\d\d(?:_|$)").ok());

fn broad_exception_target(value: Node<'_>) -> Option<Node<'_>> {
    if value.kind() != "as_pattern" {
        return Some(value);
    }
    if value.named_child_count() == 0 {
        return None;
    }
    Some(value.named_child(0).unwrap_or(value))
}

fn is_broad_exception_item(parsed: &ParsedFile, item: Node<'_>) -> bool {
    let tail = parsed
        .text_of(Some(item))
        .unwrap_or("")
        .rsplit('.')
        .next()
        .unwrap_or("");
    BROAD_EXCEPTIONS.contains(&tail)
}

fn is_broad_except_clause(parsed: &ParsedFile, clause: Node<'_>) -> bool {
    let Some(value) = clause.child_by_field_name("value") else {
        return true;
    };
    let Some(target) = broad_exception_target(value) else {
        return true;
    };
    let items = if target.kind() == "tuple" {
        named_children(target)
    } else {
        vec![target]
    };
    items.into_iter().any(|item| is_broad_exception_item(parsed, item))
}

fn record_clause(parsed: &ParsedFile, current: Node<'_>, names: &mut Vec<String>, in_broad: &mut bool) {
    names.extend(
        named_children(current)
            .into_iter()
            .filter(|child| child.kind() == "as_pattern")
            .filter_map(|child| child.child_by_field_name("alias"))
            .map(|alias| parsed.node_text(alias).to_string()),
    );
    *in_broad = *in_broad || is_broad_except_clause(parsed, current);
}

pub(super) fn enclosing_except_context(parsed: &ParsedFile, node: Node<'_>) -> (Vec<String>, bool) {
    let mut names = Vec::new();
    let mut in_broad = false;
    for ancestor in crate::syntax::python_scopes::ancestors(node) {
        if matches!(ancestor.kind(), "function_definition" | "lambda") {
            break;
        }
        if ancestor.kind() == "except_clause" {
            record_clause(parsed, ancestor, &mut names, &mut in_broad);
        }
    }
    (names, in_broad)
}

fn is_format_exc(parsed: &ParsedFile, sub: Node<'_>, bindings: &HashMap<String, String>) -> bool {
    if sub.kind() != "call" {
        return false;
    }
    let callee = callee_of(&parsed.text, sub);
    callee == "traceback.format_exc" || qualified_callee(&callee, bindings).as_deref() == Some("traceback.format_exc")
}

pub(super) fn has_format_exc(parsed: &ParsedFile, node: Node<'_>, bindings: &HashMap<String, String>) -> bool {
    subtree_nodes(node)
        .into_iter()
        .any(|sub| is_format_exc(parsed, sub, bindings))
}

fn is_bare_exc_identifier(parsed: &ParsedFile, sub: Node<'_>, exc_vars: &[String]) -> bool {
    if sub.kind() != "identifier" || !exc_vars.iter().any(|name| name == parsed.node_text(sub)) {
        return false;
    }
    !sub.parent()
        .is_some_and(|parent| parent.kind() == "attribute" && parent.child_by_field_name("attribute") == Some(sub))
}

pub(super) fn embeds_exception_var(parsed: &ParsedFile, node: Node<'_>, exc_vars: &[String]) -> bool {
    !exc_vars.is_empty()
        && subtree_nodes(node)
            .into_iter()
            .any(|sub| is_bare_exc_identifier(parsed, sub, exc_vars))
}

fn is_repr_of_exc(parsed: &ParsedFile, node: Node<'_>, exc_vars: &[String]) -> bool {
    if node.kind() != "call" || callee_of(&parsed.text, node) != "repr" {
        return false;
    }
    node.child_by_field_name("arguments")
        .is_some_and(|args| embeds_exception_var(parsed, args, exc_vars))
}

pub(super) fn has_repr_of_exc(parsed: &ParsedFile, node: Node<'_>, exc_vars: &[String]) -> bool {
    !exc_vars.is_empty()
        && subtree_nodes(node)
            .into_iter()
            .any(|sub| is_repr_of_exc(parsed, sub, exc_vars))
}

fn is_5xx_constant(parsed: &ParsedFile, node: Node<'_>) -> bool {
    let tail = parsed
        .text_of(Some(node))
        .unwrap_or("")
        .rsplit('.')
        .next()
        .unwrap_or("");
    HTTP_5XX_CONST_RE.as_ref().is_some_and(|pattern| pattern.is_match(tail))
}

pub(super) fn is_5xx_status(parsed: &ParsedFile, node: Option<Node<'_>>) -> bool {
    let Some(node) = node else {
        return false;
    };
    if node.kind() == "integer" {
        let raw = parsed.node_text(node).replace('_', "");
        return raw
            .parse::<u32>()
            .is_ok_and(|value| (HTTP_5XX_MIN..=HTTP_5XX_MAX).contains(&value));
    }
    if matches!(node.kind(), "identifier" | "attribute") {
        return is_5xx_constant(parsed, node);
    }
    false
}

pub(super) fn http_exception_args<'tree>(
    parsed: &ParsedFile,
    call: Node<'tree>,
) -> (Option<Node<'tree>>, Option<Node<'tree>>) {
    let Some(args_node) = call.child_by_field_name("arguments") else {
        return (None, None);
    };
    let args = named_children(args_node);
    let keywords = keyword_values(&parsed.text, &args);
    let positional = positional_arguments(&args);
    let status = keywords
        .get("status_code")
        .copied()
        .or_else(|| positional.first().copied());
    let detail = keywords.get("detail").copied().or_else(|| positional.get(1).copied());
    (status, detail)
}

pub(super) fn response_status<'tree>(parsed: &ParsedFile, call: Node<'tree>) -> Option<Node<'tree>> {
    let args_node = call.child_by_field_name("arguments")?;
    let keyword = keyword_values(&parsed.text, &named_children(args_node));
    keyword.get("status_code").or_else(|| keyword.get("status")).copied()
}
