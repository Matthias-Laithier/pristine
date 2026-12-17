use rustc_hash::FxHashMap;
use tree_sitter::Node;

use super::super::common::{SCRIPT_FUNCTION_KINDS, children, finding, first_named, unwrap_parens};
use super::CHECK_ID;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::parsing::{line_of, owned_nodes, subtree_nodes};
use crate::syntax::{Language, ParsedFile};

const ASSERTION_KINDS: &[&str] = &["as_expression", "type_assertion"];
const RUNTIME_TS_KINDS: &[&str] = &["enum_declaration", "internal_module", "module"];
const UNKNOWN_COMPOSITES: &[&str] = &["parenthesized_type", "union_type", "intersection_type"];
const EXEMPT_CAST_TARGETS: &[&str] = &["const", "unknown", "any"];
const BUILTIN_ERROR_CTORS: &[&str] = &[
    "Error",
    "TypeError",
    "RangeError",
    "SyntaxError",
    "ReferenceError",
    "URIError",
    "EvalError",
    "AggregateError",
];
const ENUM_MSG: &str =
    "runtime TypeScript enum/namespace breaks erasableSyntaxOnly; use string literal unions or 'as const' objects";
const OBJECT_AS_MSG: &str =
    "type assertion on object literal hides missing or excess fields; annotate the variable or use 'satisfies'";
const CHAINED_AS_MSG: &str = "chained type assertion bypasses type checking; validate or map explicitly";
const PASSTHROUGH_MSG: &str = "redundant catch clause only rethrows the caught error; remove the catch block";

fn is_typescript(parsed: &ParsedFile) -> bool {
    matches!(parsed.language, Language::TypeScript | Language::Tsx)
}

fn enum_namespace_findings(parsed: &ParsedFile) -> Vec<Finding> {
    let mut findings = Vec::new();
    if !is_typescript(parsed)
        || (!parsed.text.contains("enum") && !parsed.text.contains("namespace") && !parsed.text.contains("module"))
    {
        return findings;
    }
    for node in parsed.nodes_of(RUNTIME_TS_KINDS) {
        if node
            .parent()
            .is_some_and(|parent| parent.kind() == "ambient_declaration")
        {
            continue;
        }
        findings.push(finding(parsed, CHECK_ID, line_of(node), Severity::Warning, ENUM_MSG));
    }
    findings
}

fn assertion_parts(node: Node<'_>) -> Option<(Node<'_>, Node<'_>)> {
    let mut expression = first_named(node)?;
    let last_index = u32::try_from(node.named_child_count().checked_sub(1)?).ok()?;
    let mut target = node.named_child(last_index)?;
    if node.kind() == "type_assertion" {
        let outer_expression = expression;
        expression = target;
        target = first_named(outer_expression)?;
    }
    while expression.kind() == "parenthesized_expression" && expression.named_child_count() > 0 {
        expression = first_named(expression)?;
    }
    Some((expression, target))
}

fn remains_unknown(parsed: &ParsedFile, node: Node<'_>) -> bool {
    let mut results: FxHashMap<usize, bool> = FxHashMap::default();
    for current in subtree_nodes(node).into_iter().rev() {
        let values: Vec<bool> = if UNKNOWN_COMPOSITES.contains(&current.kind()) {
            children(current)
                .into_iter()
                .map(|child| results.get(&child.id()).copied().unwrap_or(false))
                .collect()
        } else {
            Vec::new()
        };
        let combined = if current.kind() == "union_type" {
            values.iter().any(|value| *value)
        } else {
            !values.is_empty() && values.iter().all(|value| *value)
        };
        let unknown = current.kind() == "predefined_type" && parsed.node_text(current) == "unknown";
        results.insert(current.id(), combined || unknown);
    }
    results.get(&node.id()).copied().unwrap_or(false)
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
    !children(object).into_iter().any(|child| child.kind() != "comment")
}

fn has_css_custom_prop(parsed: &ParsedFile, object: Node<'_>) -> bool {
    children(object).into_iter().any(|child| {
        if child.kind() != "pair" {
            return false;
        }
        let Some(mut key) = child.child_by_field_name("key") else {
            return false;
        };
        if key.kind() == "computed_property_name" && key.named_child_count() > 0 {
            let Some(inner) = key.named_child(0) else {
                return false;
            };
            key = inner;
        }
        parsed.node_text(key).trim_matches(['"', '\'', '`']).starts_with("--")
    })
}

fn is_exempt_object_cast(parsed: &ParsedFile, object: Node<'_>, target: Node<'_>) -> bool {
    if is_excluded_target(parsed, target) || is_empty_object(object) {
        return true;
    }
    parsed.node_text(target).trim().ends_with("CSSProperties") && has_css_custom_prop(parsed, object)
}

fn assertion_findings(parsed: &ParsedFile) -> Vec<Finding> {
    let mut findings = Vec::new();
    if !is_typescript(parsed) {
        return findings;
    }
    for node in parsed.nodes_of(ASSERTION_KINDS) {
        if node.named_child_count() < 2 {
            continue;
        }
        let Some((expression, target)) = assertion_parts(node) else {
            continue;
        };
        if node.kind() == "as_expression"
            && expression.kind() == "object"
            && !is_exempt_object_cast(parsed, expression, target)
        {
            findings.push(finding(
                parsed,
                CHECK_ID,
                line_of(node),
                Severity::Warning,
                OBJECT_AS_MSG,
            ));
        }
        if is_chained_cast(parsed, node, expression, target) {
            findings.push(finding(
                parsed,
                CHECK_ID,
                line_of(node),
                Severity::Error,
                CHAINED_AS_MSG,
            ));
        }
    }
    findings
}

fn is_passthrough_catch(parsed: &ParsedFile, body: Node<'_>, error_name: &str) -> bool {
    let statements = children(body);
    if statements.len() != 1 || statements[0].kind() != "throw_statement" || statements[0].named_child_count() == 0 {
        return false;
    }
    statements[0]
        .named_child(0)
        .is_some_and(|thrown| thrown.kind() == "identifier" && parsed.node_text(thrown) == error_name)
}

fn is_error_ref(parsed: &ParsedFile, node: Node<'_>, error_name: &str) -> bool {
    if node.kind() == "shorthand_property_identifier" {
        return parsed.node_text(node) == error_name;
    }
    if node.kind() != "identifier" || parsed.node_text(node) != error_name {
        return false;
    }
    node.parent().is_none_or(|parent| {
        parent.kind() != "member_expression" || parent.child_by_field_name("property") != Some(node)
    })
}

fn preserves_cause(parsed: &ParsedFile, arguments: Node<'_>, error_name: &str) -> bool {
    subtree_nodes(arguments).into_iter().any(|node| {
        (node.kind() == "pair" && node.child_by_field_name("key").map(|key| parsed.node_text(key)) == Some("cause"))
            || is_error_ref(parsed, node, error_name)
    })
}

fn lost_cause_throws(parsed: &ParsedFile, body: Node<'_>, error_name: &str) -> Vec<Finding> {
    let mut findings = Vec::new();
    for node in owned_nodes(body, SCRIPT_FUNCTION_KINDS) {
        if node.kind() != "throw_statement" || node.named_child_count() == 0 {
            continue;
        }
        let Some(first) = node.named_child(0) else {
            continue;
        };
        let thrown = unwrap_parens(first);
        if thrown.kind() != "new_expression" {
            continue;
        }
        let constructor = thrown
            .child_by_field_name("constructor")
            .map(|node| parsed.node_text(node))
            .unwrap_or("");
        if !BUILTIN_ERROR_CTORS.contains(&constructor) {
            continue;
        }
        let arguments = thrown.child_by_field_name("arguments");
        if arguments.is_none_or(|args| !preserves_cause(parsed, args, error_name)) {
            findings.push(finding(
                parsed,
                CHECK_ID,
                line_of(node),
                Severity::Warning,
                format!("preserve the original error with '{{ cause: {error_name} }}' when wrapping exceptions"),
            ));
        }
    }
    findings
}

fn try_catch_findings(parsed: &ParsedFile) -> Vec<Finding> {
    let mut findings = Vec::new();
    if !parsed.text.contains("catch") {
        return findings;
    }
    for clause in parsed.nodes_of(&["catch_clause"]) {
        let Some(parameter) = clause.child_by_field_name("parameter") else {
            continue;
        };
        let Some(body) = clause.child_by_field_name("body") else {
            continue;
        };
        if parameter.kind() != "identifier" {
            continue;
        }
        let error_name = parsed.node_text(parameter);
        if is_passthrough_catch(parsed, body, error_name) {
            findings.push(finding(
                parsed,
                CHECK_ID,
                line_of(clause),
                Severity::Warning,
                PASSTHROUGH_MSG,
            ));
        } else {
            findings.extend(lost_cause_throws(parsed, body, error_name));
        }
    }
    findings
}

pub(super) fn types_and_error_findings(parsed: &ParsedFile) -> Vec<Finding> {
    let mut findings = enum_namespace_findings(parsed);
    findings.extend(assertion_findings(parsed));
    findings.extend(try_catch_findings(parsed));
    findings
}
