use tree_sitter::Node;

use super::{CALLBACK_KINDS, CHECK_ID, method_name};
use crate::checks::boundaries::execution_b::common::{SCRIPT_FUNCTION_KINDS, callee_of, error, unwrap_parens};
use crate::reports::findings::Finding;
use crate::syntax::parsing::{line_of, owned_nodes, returns_jsx};
use crate::syntax::{Language, ParsedFile, named_children};

const MUTATING_ARRAY_METHODS: &[&str] = &["sort", "reverse"];
const COPY_SUFFIXES: &[&str] = &[".slice", ".concat", ".filter", ".map", ".flat", ".flatMap"];
const COPY_CALLS: &[&str] = &[
    "Array.from",
    "Object.keys",
    "Object.values",
    "Object.entries",
    "structuredClone",
];
const SORT_NO_CMP_MSG: &str =
    "sort() sorts lexicographically and mutates in place; pass a comparator and prefer toSorted()";
const REDUCE_SPREAD_MSG: &str = "spreading the accumulator in reduce() causes O(n^2) copying; mutate a fresh local accumulator or use Object.fromEntries/map";

fn is_jsx_language(parsed: &ParsedFile) -> bool {
    parsed.language == Language::Tsx
        || (parsed.language == Language::JavaScript
            && parsed.pure_path().extension().and_then(|ext| ext.to_str()) == Some("jsx"))
}

fn is_react_name(parsed: &ParsedFile, function: Node<'_>, name: &str) -> bool {
    let hook =
        name.starts_with("use") && name.chars().count() > 3 && name.chars().nth(3).is_some_and(|ch| ch.is_uppercase());
    hook || (name.chars().next().is_some_and(|ch| ch.is_uppercase())
        && (is_jsx_language(parsed) || returns_jsx(function)))
}

fn enclosing_react_name<'text>(parsed: &'text ParsedFile, node: Node<'_>) -> Option<&'text str> {
    let mut parent = node.parent();
    while let Some(current) = parent {
        if SCRIPT_FUNCTION_KINDS.contains(&current.kind())
            && let Some(name) = parsed.script_function_name(current)
            && is_react_name(parsed, current, name)
        {
            return Some(name);
        }
        parent = current.parent();
    }
    None
}

fn is_fresh_copy(parsed: &ParsedFile, object: Node<'_>) -> bool {
    let target = unwrap_parens(object);
    if target.kind() == "array" {
        return true;
    }
    if target.kind() != "call_expression" {
        return false;
    }
    let callee = callee_of(parsed, target);
    COPY_CALLS.contains(&callee.as_ref()) || COPY_SUFFIXES.iter().any(|suffix| callee.ends_with(suffix))
}

fn react_mutation_finding(
    parsed: &ParsedFile,
    call: Node<'_>,
    method: &str,
    object: Option<Node<'_>>,
) -> Option<Finding> {
    if object.is_none_or(|object| is_fresh_copy(parsed, object)) {
        return None;
    }
    let react_fn = enclosing_react_name(parsed, call)?;
    let message = format!(
        "mutating '{method}()' inside React component/hook '{react_fn}' mutates props or state in place; copy first or use toSorted()/toReversed()"
    );
    Some(error(parsed, CHECK_ID, line_of(call), message))
}

fn mutation_finding(parsed: &ParsedFile, call: Node<'_>) -> Option<Finding> {
    let function = super::member_function(call)?;
    let method = parsed.node_text(function.child_by_field_name("property")?);
    if !MUTATING_ARRAY_METHODS.contains(&method) {
        return None;
    }
    let arguments = call.child_by_field_name("arguments");
    let object = function.child_by_field_name("object");
    let keys_call = object.is_some_and(|object| {
        let target = unwrap_parens(object);
        target.kind() == "call_expression" && callee_of(parsed, target) == "Object.keys"
    });
    let sorts_lexicographically =
        method == "sort" && arguments.is_none_or(|arguments| arguments.named_child_count() == 0) && !keys_call;
    if sorts_lexicographically {
        return Some(error(parsed, CHECK_ID, line_of(call), SORT_NO_CMP_MSG));
    }
    react_mutation_finding(parsed, call, method, object)
}

fn first_param_name<'text>(parsed: &'text ParsedFile, callback: Node<'_>) -> Option<&'text str> {
    let Some(parameters) = callback.child_by_field_name("parameters") else {
        let parameter = callback.child_by_field_name("parameter")?;
        return (parameter.kind() == "identifier").then(|| parsed.node_text(parameter));
    };
    if parameters.named_child_count() == 0 {
        return None;
    }
    let first = parameters.named_child(0)?;
    let identifier = if first.kind() == "identifier" {
        first
    } else {
        first.child_by_field_name("pattern")?
    };
    (identifier.kind() == "identifier").then(|| parsed.node_text(identifier))
}

fn is_accumulator_spread(parsed: &ParsedFile, child: Node<'_>, accumulator: &str) -> bool {
    child.kind() == "spread_element"
        && child.named_child_count() > 0
        && child
            .named_child(0)
            .is_some_and(|inner| inner.kind() == "identifier" && parsed.node_text(inner) == accumulator)
}

fn spreads_acc(parsed: &ParsedFile, expression: Node<'_>, accumulator: &str) -> bool {
    let target = unwrap_parens(expression);
    matches!(target.kind(), "object" | "array")
        && named_children(target)
            .into_iter()
            .any(|child| is_accumulator_spread(parsed, child, accumulator))
}

fn returns_acc_spread(parsed: &ParsedFile, node: Node<'_>, accumulator: &str) -> bool {
    node.kind() == "return_statement"
        && node.named_child_count() > 0
        && node
            .named_child(0)
            .is_some_and(|expression| spreads_acc(parsed, expression, accumulator))
}

fn callback_spreads_acc(parsed: &ParsedFile, callback: Node<'_>, accumulator: &str) -> bool {
    let Some(body) = callback.child_by_field_name("body") else {
        return false;
    };
    if body.kind() != "statement_block" {
        return spreads_acc(parsed, body, accumulator);
    }
    owned_nodes(body, SCRIPT_FUNCTION_KINDS)
        .into_iter()
        .any(|node| returns_acc_spread(parsed, node, accumulator))
}

fn reduce_finding(parsed: &ParsedFile, call: Node<'_>) -> Option<Finding> {
    if method_name(parsed, call)? != "reduce" {
        return None;
    }
    let arguments = call.child_by_field_name("arguments")?;
    let callback = unwrap_parens(arguments.named_child(0)?);
    if !CALLBACK_KINDS.contains(&callback.kind()) {
        return None;
    }
    let accumulator = first_param_name(parsed, callback)?;
    callback_spreads_acc(parsed, callback, accumulator)
        .then(|| error(parsed, CHECK_ID, line_of(call), REDUCE_SPREAD_MSG))
}

pub(super) fn array_findings(parsed: &ParsedFile, calls: &[Node<'_>]) -> Vec<Finding> {
    let check_mutation = parsed.text.contains("sort") || parsed.text.contains("reverse");
    let check_reduce = parsed.text.contains("reduce") && parsed.text.contains("...");
    if !check_mutation && !check_reduce {
        return Vec::new();
    }
    let mut findings = Vec::new();
    for &call in calls {
        if check_mutation && let Some(found) = mutation_finding(parsed, call) {
            findings.push(found);
        }
        if check_reduce && let Some(found) = reduce_finding(parsed, call) {
            findings.push(found);
        }
    }
    findings
}
