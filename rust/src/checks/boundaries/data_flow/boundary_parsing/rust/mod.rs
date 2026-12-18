use super::error;
use crate::checks::boundaries::execution_b::rust_safety::is_in_rust_test_scope;
use crate::reports::findings::Finding;
use crate::syntax::parsing::{compact_text, owned_nodes};
use crate::syntax::{ParsedFile, named_children};
use tree_sitter::Node;

#[cfg(test)]
mod tests;

const PREFILTER: &str =
    "serde_json::Value Json<Value from_str::<Value from_slice::<Value from_reader::< axum actix_web rocket warp";
const WEB_FRAMEWORKS: &[&str] = &["axum", "actix_web", "rocket", "warp"];
const ROUTE_METHODS: &[&str] = &["get", "post", "put", "patch", "delete"];
const HANDLER_PARAMETERS: &[&str] = &[
    "State<",
    "Path<",
    "Query<",
    "HeaderMap",
    "Bytes",
    "HttpRequest",
    "Request<",
];
const JSON_METHODS: &[&str] = &["from_str", "from_slice", "from_reader"];
const JSON_PARAMETER_MESSAGE: &str =
    "route parameter accepts untyped Json<Value>; define a typed Deserialize request struct instead";
const QUERY_PARAMETER_MESSAGE: &str =
    "route parameter accepts an untyped query map; define a typed Deserialize query struct instead";
const CALL_MESSAGE: &str =
    "handler parses HTTP input directly into serde_json::Value; deserialize into a typed request struct instead";

pub(super) fn may_parse(parsed: &ParsedFile) -> bool {
    !parsed.is_test && PREFILTER.split(' ').any(|token| parsed.text.contains(token))
}

fn import_root(text: &str) -> &str {
    let path = text.trim().strip_prefix("use").unwrap_or("");
    path.trim_start()
        .trim_start_matches("::")
        .split(|character: char| character == ':' || character.is_whitespace())
        .next()
        .unwrap_or("")
}

fn has_web_import(parsed: &ParsedFile) -> bool {
    parsed
        .nodes_of(&["use_declaration"])
        .into_iter()
        .any(|node| WEB_FRAMEWORKS.contains(&import_root(parsed.node_text(node))))
}

fn is_route_attribute(parsed: &ParsedFile, attribute: Node<'_>) -> bool {
    let text = compact_text(&parsed.text, Some(attribute));
    let inner = text.strip_prefix("#[").and_then(|text| text.strip_suffix(']'));
    let Some((name, _)) = inner.and_then(|inner| inner.split_once('(')) else {
        return false;
    };
    ROUTE_METHODS.contains(&name.rsplit("::").next().unwrap_or(""))
}

fn has_route_attribute(parsed: &ParsedFile, function: Node<'_>) -> bool {
    std::iter::successors(function.prev_named_sibling(), |node| node.prev_named_sibling())
        .take_while(|node| matches!(node.kind(), "attribute_item" | "line_comment" | "block_comment"))
        .any(|node| node.kind() == "attribute_item" && is_route_attribute(parsed, node))
}

fn is_handler(parsed: &ParsedFile, function: Node<'_>) -> bool {
    if has_route_attribute(parsed, function) {
        return true;
    }
    let Some(parameters) = function.child_by_field_name("parameters") else {
        return false;
    };
    let text = compact_text(&parsed.text, Some(parameters));
    HANDLER_PARAMETERS.iter().any(|marker| text.contains(marker))
}

fn generic_arguments(text: &str) -> Option<(&str, &str)> {
    let (head, rest) = text.split_once('<')?;
    Some((head.rsplit("::").next()?, rest.strip_suffix('>')?))
}

fn is_value_type(text: &str) -> bool {
    matches!(text.trim_start_matches("::"), "Value" | "serde_json::Value")
}

fn parameter_message(parsed: &ParsedFile, parameter: Node<'_>) -> Option<&'static str> {
    let kind = parameter.child_by_field_name("type")?;
    let text = compact_text(&parsed.text, Some(kind));
    let (head, arguments) = generic_arguments(&text)?;
    match head {
        "Json" => is_value_type(arguments).then_some(JSON_PARAMETER_MESSAGE),
        "Query" => matches!(
            generic_arguments(arguments).map(|(head, _)| head),
            Some("HashMap" | "BTreeMap")
        )
        .then_some(QUERY_PARAMETER_MESSAGE),
        _ => None,
    }
}

fn parameter_findings(parsed: &ParsedFile, function: Node<'_>, findings: &mut Vec<Finding>) {
    let Some(parameters) = function.child_by_field_name("parameters") else {
        return;
    };
    for parameter in named_children(parameters) {
        if parameter.kind() == "parameter"
            && let Some(message) = parameter_message(parsed, parameter)
        {
            findings.push(error(parsed, parameter, message));
        }
    }
}

fn json_generic(callee: &str) -> Option<&str> {
    let (base, generic) = match callee.split_once("::<") {
        Some(parts) => parts,
        None => (callee, ""),
    };
    let method = base.rsplit("::").next()?;
    if !JSON_METHODS.contains(&method) {
        return None;
    }
    (base == method || base.strip_prefix("serde_json::") == Some(method)).then_some(generic)
}

fn typed_value_parent(parsed: &ParsedFile, call: Node<'_>) -> bool {
    std::iter::successors(call.parent(), |node| node.parent())
        .take_while(|node| !matches!(node.kind(), "expression_statement" | "function_item"))
        .find(|node| node.kind() == "let_declaration")
        .is_some_and(|declaration| {
            declaration
                .child_by_field_name("type")
                .is_some_and(|kind| is_value_type(&compact_text(&parsed.text, Some(kind))))
        })
}

fn untyped_call(parsed: &ParsedFile, call: Node<'_>) -> bool {
    let callee = compact_text(&parsed.text, call.child_by_field_name("function"));
    let Some(generic) = json_generic(callee.trim_start_matches("::")) else {
        return false;
    };
    let explicit_value = generic.strip_suffix('>').is_some_and(is_value_type);
    explicit_value || (generic.is_empty() && typed_value_parent(parsed, call))
}

fn call_findings(parsed: &ParsedFile, function: Node<'_>, findings: &mut Vec<Finding>) {
    for node in owned_nodes(function, &["function_item"]) {
        if node.kind() == "call_expression" && untyped_call(parsed, node) {
            findings.push(error(parsed, node, CALL_MESSAGE));
        }
    }
}

fn in_test_scope(parsed: &ParsedFile, node: Node<'_>) -> bool {
    is_in_rust_test_scope(parsed, node)
        || std::iter::successors(Some(node), |node| node.parent()).any(|ancestor| {
            ancestor.kind() == "mod_item" && parsed.text_of(ancestor.child_by_field_name("name")) == Some("tests")
        })
}

pub(super) fn findings(parsed: &ParsedFile) -> Vec<Finding> {
    let has_web_import = has_web_import(parsed);
    let mut findings = Vec::new();
    for function in parsed.nodes_of(&["function_item"]) {
        if in_test_scope(parsed, function) {
            continue;
        }
        if has_web_import {
            parameter_findings(parsed, function, &mut findings);
        }
        if is_handler(parsed, function) {
            call_findings(parsed, function, &mut findings);
        }
    }
    findings.sort_by_key(|finding| finding.line);
    findings
}
