//! SAFE-38 Python raw exception and traceback exposure in HTTP responses.

use std::collections::HashMap;
use std::sync::LazyLock;

use regex::Regex;
use tree_sitter::Node;

use super::patterns::error_finding;
use crate::reports::findings::Finding;
use crate::syntax::ParsedFile;
use crate::syntax::calls::callee_of;
use crate::syntax::parsing::subtree_nodes;
use crate::syntax::python_calls::{keyword_values, positional_arguments, qualified_callee};

const HTTP_RESPONSE_TYPES: &[&str] = &[
    "JSONResponse",
    "Response",
    "PlainTextResponse",
    "HTMLResponse",
    "jsonify",
    "make_response",
];
const BROAD_EXCEPTIONS: &[&str] = &["Exception", "BaseException"];
const HTTP_5XX_MIN: u32 = 500;
const HTTP_5XX_MAX: u32 = 599;
const ERROR_EXPOSURE_FIX: &str = "return a generic error message and log full exception details server-side";

static HTTP_5XX_CONST_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^HTTP_5\d\d(?:_|$)").expect("valid 5xx constant regex"));

fn except_clause_aliases(parsed: &ParsedFile, clause: Node<'_>) -> Vec<String> {
    crate::syntax::named_children(clause)
        .into_iter()
        .filter(|child| child.kind() == "as_pattern")
        .filter_map(|child| child.child_by_field_name("alias"))
        .map(|alias| parsed.node_text(alias).to_string())
        .collect()
}

fn is_broad_except_clause(parsed: &ParsedFile, clause: Node<'_>) -> bool {
    let Some(value) = clause.child_by_field_name("value") else {
        return true;
    };
    let target = if value.kind() == "as_pattern" {
        if value.named_child_count() == 0 {
            return true;
        }
        value.named_child(0).unwrap_or(value)
    } else {
        value
    };
    let items = if target.kind() == "tuple" {
        crate::syntax::named_children(target)
    } else {
        vec![target]
    };
    items.into_iter().any(|item| {
        parsed
            .text_of(Some(item))
            .unwrap_or("")
            .rsplit('.')
            .next()
            .is_some_and(|tail| BROAD_EXCEPTIONS.contains(&tail))
    })
}

fn enclosing_except_context(parsed: &ParsedFile, node: Node<'_>) -> (Vec<String>, bool) {
    let mut names = Vec::new();
    let mut in_broad = false;
    let mut parent = node.parent();
    while let Some(current) = parent {
        if matches!(current.kind(), "function_definition" | "lambda") {
            break;
        }
        if current.kind() == "except_clause" {
            for alias in except_clause_aliases(parsed, current) {
                names.push(alias);
            }
            in_broad = in_broad || is_broad_except_clause(parsed, current);
        }
        parent = current.parent();
    }
    (names, in_broad)
}

fn has_format_exc(parsed: &ParsedFile, node: Node<'_>, bindings: &HashMap<String, String>) -> bool {
    subtree_nodes(node).into_iter().any(|sub| {
        if sub.kind() != "call" {
            return false;
        }
        let callee = callee_of(&parsed.text, sub);
        callee == "traceback.format_exc"
            || qualified_callee(&callee, bindings).as_deref() == Some("traceback.format_exc")
    })
}

fn is_bare_exc_identifier(parsed: &ParsedFile, sub: Node<'_>, exc_vars: &[String]) -> bool {
    if sub.kind() != "identifier" || !exc_vars.iter().any(|name| name == parsed.node_text(sub)) {
        return false;
    }
    !sub.parent()
        .is_some_and(|parent| parent.kind() == "attribute" && parent.child_by_field_name("attribute") == Some(sub))
}

fn embeds_exception_var(parsed: &ParsedFile, node: Node<'_>, exc_vars: &[String]) -> bool {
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

fn has_repr_of_exc(parsed: &ParsedFile, node: Node<'_>, exc_vars: &[String]) -> bool {
    !exc_vars.is_empty()
        && subtree_nodes(node)
            .into_iter()
            .any(|sub| is_repr_of_exc(parsed, sub, exc_vars))
}

fn is_5xx_status(parsed: &ParsedFile, node: Option<Node<'_>>) -> bool {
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
        let tail = parsed
            .text_of(Some(node))
            .unwrap_or("")
            .rsplit('.')
            .next()
            .unwrap_or("");
        return HTTP_5XX_CONST_RE.is_match(tail);
    }
    false
}

fn http_exception_args<'tree>(parsed: &ParsedFile, call: Node<'tree>) -> (Option<Node<'tree>>, Option<Node<'tree>>) {
    let Some(args_node) = call.child_by_field_name("arguments") else {
        return (None, None);
    };
    let args = crate::syntax::named_children(args_node);
    let keywords = keyword_values(&parsed.text, &args);
    let positional = positional_arguments(&args);
    let status = keywords
        .get("status_code")
        .copied()
        .or_else(|| positional.first().copied());
    let detail = keywords.get("detail").copied().or_else(|| positional.get(1).copied());
    (status, detail)
}

fn response_status<'tree>(parsed: &ParsedFile, call: Node<'tree>) -> Option<Node<'tree>> {
    let args_node = call.child_by_field_name("arguments")?;
    let keyword = keyword_values(&parsed.text, &crate::syntax::named_children(args_node));
    keyword.get("status_code").or_else(|| keyword.get("status")).copied()
}

fn http_exception_exposure(parsed: &ParsedFile, call: Node<'_>, bindings: &HashMap<String, String>) -> Option<Finding> {
    let (status_node, detail) = http_exception_args(parsed, call);
    let detail = detail?;
    let (exc_vars, in_broad) = enclosing_except_context(parsed, call);
    let exposed = has_format_exc(parsed, detail, bindings)
        || has_repr_of_exc(parsed, detail, &exc_vars)
        || ((is_5xx_status(parsed, status_node) || in_broad) && embeds_exception_var(parsed, detail, &exc_vars));
    exposed.then(|| {
        error_finding(
            parsed,
            call,
            format!("exposes raw exception details in HTTPException; {ERROR_EXPOSURE_FIX}"),
        )
    })
}

fn http_call_exposure(parsed: &ParsedFile, call: Node<'_>, bindings: &HashMap<String, String>) -> Option<Finding> {
    let callee = callee_of(&parsed.text, call);
    let tail = callee.rsplit('.').next().unwrap_or("");
    if tail == "HTTPException" {
        return http_exception_exposure(parsed, call, bindings);
    }
    if !HTTP_RESPONSE_TYPES.contains(&tail) {
        return None;
    }
    if has_format_exc(parsed, call, bindings) {
        return Some(error_finding(
            parsed,
            call,
            format!("exposes raw traceback in '{tail}'; {ERROR_EXPOSURE_FIX}"),
        ));
    }
    let (exc_vars, in_broad) = enclosing_except_context(parsed, call);
    if has_repr_of_exc(parsed, call, &exc_vars)
        || ((is_5xx_status(parsed, response_status(parsed, call)) || in_broad)
            && embeds_exception_var(parsed, call, &exc_vars))
    {
        return Some(error_finding(
            parsed,
            call,
            format!("exposes raw exception details in '{tail}'; {ERROR_EXPOSURE_FIX}"),
        ));
    }
    None
}

pub fn scan_python_http_errors(parsed: &ParsedFile, bindings: &HashMap<String, String>, findings: &mut Vec<Finding>) {
    let mut reported: Vec<usize> = Vec::new();
    for call in parsed.nodes_of(&["call"]) {
        if let Some(finding) = http_call_exposure(parsed, call, bindings) {
            if !reported.contains(&finding.line) {
                reported.push(finding.line);
                findings.push(finding);
            }
        }
    }
}
