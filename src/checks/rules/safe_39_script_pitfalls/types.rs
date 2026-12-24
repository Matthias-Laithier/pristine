use tree_sitter::Node;

use super::CHECK_ID;
use crate::checks::boundaries::execution_b::common::{error, warning};
use crate::reports::findings::Finding;
use crate::syntax::parsing::line_of;
use crate::syntax::{Language, ParsedFile, named_children};

const ASSERTION_KINDS: &[&str] = &["as_expression", "type_assertion"];
const RUNTIME_TS_KINDS: &[&str] = &["enum_declaration", "internal_module", "module"];
const UNKNOWN_COMPOSITES: &[&str] = &["parenthesized_type", "union_type", "intersection_type"];
const EXEMPT_CAST_TARGETS: &[&str] = &["const", "unknown", "any"];
const ENUM_MSG: &str =
    "runtime TypeScript enum/namespace breaks erasableSyntaxOnly; use string literal unions or 'as const' objects";
const OBJECT_AS_MSG: &str =
    "type assertion on object literal hides missing or excess fields; annotate the variable or use 'satisfies'";
const CHAINED_AS_MSG: &str = "chained type assertion bypasses type checking; validate or map explicitly";

fn is_typescript(parsed: &ParsedFile) -> bool {
    matches!(parsed.language, Language::TypeScript | Language::Tsx)
}

fn enum_namespace_findings(parsed: &ParsedFile) -> Vec<Finding> {
    if !is_typescript(parsed)
        || (!parsed.text.contains("enum") && !parsed.text.contains("namespace") && !parsed.text.contains("module"))
    {
        return Vec::new();
    }
    parsed
        .nodes_of(RUNTIME_TS_KINDS)
        .into_iter()
        .filter(|node| {
            !node
                .parent()
                .is_some_and(|parent| parent.kind() == "ambient_declaration")
        })
        .map(|node| warning(parsed, CHECK_ID, line_of(node), ENUM_MSG))
        .collect()
}

fn assertion_parts(node: Node<'_>) -> Option<(Node<'_>, Node<'_>)> {
    let mut expression = node.named_child(0)?;
    let last_index = u32::try_from(node.named_child_count().checked_sub(1)?).ok()?;
    let mut target = node.named_child(last_index)?;
    if node.kind() == "type_assertion" {
        let outer_expression = expression;
        expression = target;
        target = outer_expression.named_child(0)?;
    }
    while expression.kind() == "parenthesized_expression" && expression.named_child_count() > 0 {
        expression = expression.named_child(0)?;
    }
    Some((expression, target))
}

fn remains_unknown(parsed: &ParsedFile, node: Node<'_>) -> bool {
    if node.kind() == "predefined_type" {
        return parsed.node_text(node) == "unknown";
    }
    if !UNKNOWN_COMPOSITES.contains(&node.kind()) {
        return false;
    }
    let values: Vec<bool> = named_children(node)
        .into_iter()
        .map(|child| remains_unknown(parsed, child))
        .collect();
    if node.kind() == "union_type" {
        values.iter().any(|value| *value)
    } else {
        !values.is_empty() && values.iter().all(|value| *value)
    }
}

fn is_excluded_target(parsed: &ParsedFile, target: Node<'_>) -> bool {
    EXEMPT_CAST_TARGETS.contains(&parsed.node_text(target)) || remains_unknown(parsed, target)
}

fn is_chained_cast(parsed: &ParsedFile, node: Node<'_>, expression: Node<'_>, target: Node<'_>) -> bool {
    if !ASSERTION_KINDS.contains(&expression.kind()) || expression.named_child_count() < 2 {
        return false;
    }
    if node
        .parent()
        .is_some_and(|parent| ASSERTION_KINDS.contains(&parent.kind()))
        || parsed.node_text(target) == "const"
    {
        return false;
    }
    assertion_parts(expression).is_some_and(|(_, inner_target)| !is_excluded_target(parsed, inner_target))
}

fn is_empty_object(object: Node<'_>) -> bool {
    !named_children(object)
        .into_iter()
        .any(|child| child.kind() != "comment")
}

fn pair_key_is_custom_prop(parsed: &ParsedFile, pair: Node<'_>) -> bool {
    let Some(mut key) = pair.child_by_field_name("key") else {
        return false;
    };
    if key.kind() == "computed_property_name" {
        key = key.named_child(0).unwrap_or(key);
    }
    parsed.node_text(key).trim_matches(['"', '\'', '`']).starts_with("--")
}

fn has_css_custom_prop(parsed: &ParsedFile, object: Node<'_>) -> bool {
    named_children(object)
        .into_iter()
        .any(|child| child.kind() == "pair" && pair_key_is_custom_prop(parsed, child))
}

fn is_exempt_object_cast(parsed: &ParsedFile, object: Node<'_>, target: Node<'_>) -> bool {
    if is_excluded_target(parsed, target) || is_empty_object(object) {
        return true;
    }
    parsed.node_text(target).trim().ends_with("CSSProperties") && has_css_custom_prop(parsed, object)
}

fn object_cast_finding(parsed: &ParsedFile, node: Node<'_>, expression: Node<'_>, target: Node<'_>) -> Option<Finding> {
    let casts_object = node.kind() == "as_expression" && expression.kind() == "object";
    (casts_object && !is_exempt_object_cast(parsed, expression, target))
        .then(|| warning(parsed, CHECK_ID, line_of(node), OBJECT_AS_MSG))
}

fn assertion_node_findings(parsed: &ParsedFile, node: Node<'_>) -> Vec<Finding> {
    if node.named_child_count() < 2 {
        return Vec::new();
    }
    let Some((expression, target)) = assertion_parts(node) else {
        return Vec::new();
    };
    let mut findings: Vec<Finding> = object_cast_finding(parsed, node, expression, target)
        .into_iter()
        .collect();
    if is_chained_cast(parsed, node, expression, target) {
        findings.push(error(parsed, CHECK_ID, line_of(node), CHAINED_AS_MSG));
    }
    findings
}

pub(super) fn type_findings(parsed: &ParsedFile) -> Vec<Finding> {
    if !is_typescript(parsed) {
        return Vec::new();
    }
    let mut findings = enum_namespace_findings(parsed);
    if !parsed.text.contains("as") && !parsed.text.contains('<') {
        return findings;
    }
    for node in parsed.nodes_of(ASSERTION_KINDS) {
        findings.extend(assertion_node_findings(parsed, node));
    }
    findings
}
