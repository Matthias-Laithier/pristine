use super::python_route_types::{contains_raw_dict, is_dependency_param, parameter_name_and_type};
use super::{Bindings, PYDANTIC_VALIDATORS, SCOPE_BREAK_KINDS, error, error_at};
use crate::clients::syntax::qualified_callee;
use crate::reports::findings::Finding;
use crate::syntax::calls::callee_of;
use crate::syntax::parsing::owned_nodes;
use crate::syntax::{ParsedFile, line_of, named_children};
use tree_sitter::Node;

const WEB_FRAMEWORKS: &[&str] = &[
    "fastapi",
    "starlette",
    "flask",
    "litestar",
    "sanic",
    "quart",
    "aiohttp",
    "bottle",
];
const ROUTE_METHODS: &[&str] = &["get", "post", "put", "patch", "delete", "options", "head", "api_route"];
const ROUTE_RECEIVERS: &[&str] = &["app", "router", "bp"];
const ROUTE_RECEIVER_SUFFIXES: &[&str] = &["_app", "_router", "_bp"];
const ROUTE_DICT_FIX: &str = "define a Pydantic BaseModel for the request body instead of accepting a raw dict";
const ROUTE_JSON_FIX: &str =
    "declare a Pydantic BaseModel parameter or validate with model_validate instead of raw request.json()";

fn is_route_decorator_expr(
    parsed: &ParsedFile,
    expression: Option<Node<'_>>,
    bindings: &Bindings,
    has_web_import: bool,
) -> bool {
    let Some(expression) = expression.filter(|expr| expr.kind() == "call") else {
        return false;
    };
    let callee = callee_of(&parsed.text, expression);
    let Some((receiver, method)) = callee.rsplit_once('.') else {
        return false;
    };
    if !ROUTE_METHODS.contains(&method)
        || qualified_callee(&callee, bindings)
            .is_some_and(|qualified| !WEB_FRAMEWORKS.contains(&qualified.split('.').next().unwrap_or("")))
    {
        return false;
    }
    let tail = receiver.rsplit('.').next().unwrap_or("").to_lowercase();
    ROUTE_RECEIVERS.contains(&tail.as_str())
        || ROUTE_RECEIVER_SUFFIXES.iter().any(|suffix| tail.ends_with(suffix))
        || has_web_import
}

fn is_route_decorated(parsed: &ParsedFile, decorated: Node<'_>, bindings: &Bindings, has_web_import: bool) -> bool {
    named_children(decorated)
        .into_iter()
        .filter(|child| child.kind() == "decorator")
        .any(|child| {
            let expression = named_children(child).into_iter().next();
            is_route_decorator_expr(parsed, expression, bindings, has_web_import)
        })
}

fn route_param_findings(parsed: &ParsedFile, function: Node<'_>, bindings: &Bindings, findings: &mut Vec<Finding>) {
    let params = function
        .child_by_field_name("parameters")
        .map(named_children)
        .unwrap_or_default();
    findings.extend(params.into_iter().filter_map(|param| {
        let (name, annotation) = parameter_name_and_type(parsed, param);
        (!name.is_empty()
            && !is_dependency_param(parsed, param, annotation, bindings)
            && contains_raw_dict(parsed, annotation))
        .then(|| {
            error(
                parsed,
                param,
                format!("route parameter '{name}' accepts a raw dict; {ROUTE_DICT_FIX}"),
            )
        })
    }));
}

fn json_calls(parsed: &ParsedFile, function: Node<'_>) -> Option<Vec<(usize, String)>> {
    owned_nodes(function, SCOPE_BREAK_KINDS)
        .into_iter()
        .try_fold(Vec::new(), |mut calls, node| {
            if node.kind() != "call" {
                return Some(calls);
            }
            let callee = callee_of(&parsed.text, node);
            if PYDANTIC_VALIDATORS.contains(&callee.rsplit('.').next().unwrap_or("")) {
                return None;
            }
            if callee.ends_with(".json") {
                calls.push((line_of(node), callee.to_string()));
            }
            Some(calls)
        })
}

fn route_json_findings(parsed: &ParsedFile, function: Node<'_>, check_json: bool, findings: &mut Vec<Finding>) {
    if !check_json || !parsed.text_of(Some(function)).unwrap_or("").contains("json") {
        return;
    }
    let Some(calls) = json_calls(parsed, function) else {
        return;
    };
    findings.extend(calls.into_iter().map(|(line, callee)| {
        error_at(
            parsed,
            line,
            format!("route reads '{callee}()' without Pydantic validation; {ROUTE_JSON_FIX}"),
        )
    }));
}

pub(super) fn route_findings(parsed: &ParsedFile, bindings: &Bindings, findings: &mut Vec<Finding>) {
    let has_json = parsed.text.contains("json");
    let has_web = parsed.has_kind("decorated_definition")
        && bindings
            .values()
            .any(|target| WEB_FRAMEWORKS.contains(&target.split('.').next().unwrap_or("")));
    let functions = parsed
        .nodes_of(&["decorated_definition"])
        .into_iter()
        .filter_map(|decorated| {
            let function = decorated
                .child_by_field_name("definition")
                .filter(|definition| definition.kind() == "function_definition")?;
            Some((decorated, function))
        });
    for (decorated, function) in functions {
        if is_route_decorated(parsed, decorated, bindings, has_web) {
            route_param_findings(parsed, function, bindings, findings);
            route_json_findings(parsed, function, has_json, findings);
        }
    }
}
