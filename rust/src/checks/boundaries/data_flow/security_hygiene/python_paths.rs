//! SAFE-38 Python path traversal joins in route handlers.

use std::collections::{HashMap, HashSet};

use tree_sitter::Node;

use super::patterns::error_finding;
use crate::reports::findings::Finding;
use crate::syntax::calls::callee_of;
use crate::syntax::parsing::{module_statements, owned_nodes};
use crate::syntax::python_calls::qualified_callee;
use crate::syntax::{ParsedFile, line_of, named_children};

const MIN_JOIN_ARGS: usize = 2;
const ROUTE_METHODS: &[&str] = &[
    "get",
    "post",
    "put",
    "patch",
    "delete",
    "options",
    "head",
    "api_route",
    "route",
];
const ROUTE_RECEIVERS: &[&str] = &["app", "router", "bp"];
const ROUTE_RECEIVER_SUFFIXES: &[&str] = &["_app", "_router", "_bp"];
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
const IGNORED_ROUTE_PARAMS: &[&str] = &["self", "cls", "request", "response", "req", "res", "db", "session"];
const SCOPE_BREAK_KINDS: &[&str] = &["function_definition", "lambda"];
const PATH_JOIN_CALLS: &[&str] = &["os.path.join", "posixpath.join", "ntpath.join"];
const PATH_CTORS: &[&str] = &["Path", "pathlib.Path", "PurePath", "pathlib.PurePath"];
const TRAVERSAL_FIX: &str =
    "resolve the path and verify containment with is_relative_to(), startswith(), or os.path.commonpath()";

fn is_route_decorated(
    parsed: &ParsedFile,
    decorated: Node<'_>,
    bindings: &HashMap<String, String>,
    has_web: bool,
) -> bool {
    for child in named_children(decorated) {
        if child.kind() != "decorator" {
            continue;
        }
        let Some(expression) = named_children(child)
            .into_iter()
            .next()
            .filter(|node| node.kind() == "call")
        else {
            continue;
        };
        let callee = callee_of(&parsed.text, expression);
        let (receiver, method) = callee
            .rsplit_once('.')
            .map_or(("", callee.as_ref()), |(receiver, method)| (receiver, method));
        if receiver.is_empty() || !ROUTE_METHODS.contains(&method) {
            continue;
        }
        if let Some(qualified) = qualified_callee(&callee, bindings) {
            if !WEB_FRAMEWORKS.contains(&qualified.split('.').next().unwrap_or("")) {
                continue;
            }
        }
        let tail = receiver.rsplit('.').next().unwrap_or("").to_lowercase();
        if ROUTE_RECEIVERS.contains(&tail.as_str())
            || ROUTE_RECEIVER_SUFFIXES.iter().any(|suffix| tail.ends_with(suffix))
            || has_web
        {
            return true;
        }
    }
    false
}

fn parameter_name(parsed: &ParsedFile, param: Node<'_>) -> String {
    if param.kind() == "identifier" {
        return parsed.node_text(param).to_string();
    }
    if let Some(name) = parsed.text_of(param.child_by_field_name("name")) {
        return name.to_string();
    }
    named_children(param)
        .into_iter()
        .next()
        .map(|first| parsed.node_text(first).to_string())
        .unwrap_or_default()
}

fn route_param_names(parsed: &ParsedFile, function: Node<'_>) -> HashSet<String> {
    let Some(params) = function.child_by_field_name("parameters") else {
        return HashSet::new();
    };
    named_children(params)
        .into_iter()
        .map(|param| parameter_name(parsed, param))
        .filter(|name| !name.is_empty() && !IGNORED_ROUTE_PARAMS.contains(&name.as_str()))
        .collect()
}

fn is_path_root(
    parsed: &ParsedFile,
    node: Option<Node<'_>>,
    path_vars: &HashSet<String>,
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

fn first_param_ref(parsed: &ParsedFile, nodes: &[Node<'_>], params: &HashSet<String>) -> Option<String> {
    nodes.iter().find_map(|argument| {
        (argument.kind() == "identifier")
            .then(|| parsed.node_text(*argument))
            .filter(|name| params.contains(*name))
            .map(str::to_string)
    })
}

fn route_path_param(
    parsed: &ParsedFile,
    node: Node<'_>,
    params: &HashSet<String>,
    path_vars: &HashSet<String>,
    bindings: &HashMap<String, String>,
) -> Option<String> {
    if node.kind() == "binary_operator"
        && parsed.text_of(node.child_by_field_name("operator")) == Some("/")
        && is_path_root(parsed, node.child_by_field_name("left"), path_vars, bindings)
    {
        let right = node.child_by_field_name("right");
        return first_param_ref(parsed, &right.into_iter().collect::<Vec<_>>(), params);
    }
    if node.kind() != "call" {
        return None;
    }
    let callee = callee_of(&parsed.text, node);
    let qualified = qualified_callee(&callee, bindings).unwrap_or_else(|| callee.to_string());
    let args: Vec<Node<'_>> = node
        .child_by_field_name("arguments")
        .map(named_children)
        .unwrap_or_default();
    if (PATH_JOIN_CALLS.contains(&qualified.as_str()) || PATH_CTORS.contains(&qualified.as_str()))
        && args.len() >= MIN_JOIN_ARGS
    {
        return first_param_ref(parsed, &args[1..], params);
    }
    if callee.ends_with(".joinpath") {
        return first_param_ref(parsed, &args, params);
    }
    None
}

fn has_py_containment(parsed: &ParsedFile, function: Node<'_>, params: &HashSet<String>) -> bool {
    let mut has_resolve = false;
    let mut has_relative = false;
    for node in owned_nodes(function, SCOPE_BREAK_KINDS) {
        if node.kind() != "call" {
            continue;
        }
        let callee = callee_of(&parsed.text, node);
        let (receiver, tail) = callee.rsplit_once('.').unwrap_or(("", callee.as_ref()));
        if tail == "commonpath" {
            return true;
        }
        if tail == "resolve" {
            has_resolve = true;
        } else if tail == "is_relative_to" {
            has_relative = true;
        } else if tail == "startswith" && !params.contains(receiver) {
            return true;
        }
    }
    has_resolve && has_relative
}

fn track_path_var(
    parsed: &ParsedFile,
    node: Node<'_>,
    path_vars: &mut HashSet<String>,
    bindings: &HashMap<String, String>,
) {
    if node.kind() != "assignment" {
        return;
    }
    let Some(left) = node
        .child_by_field_name("left")
        .filter(|left| left.kind() == "identifier")
    else {
        return;
    };
    if is_path_root(parsed, node.child_by_field_name("right"), path_vars, bindings) {
        path_vars.insert(parsed.node_text(left).to_string());
    }
}

fn scan_route_body(
    parsed: &ParsedFile,
    function: Node<'_>,
    params: &HashSet<String>,
    module_paths: &HashSet<String>,
    bindings: &HashMap<String, String>,
    findings: &mut Vec<Finding>,
) {
    let mut path_vars = module_paths.clone();
    let mut reported: Vec<usize> = Vec::new();
    for node in owned_nodes(function, SCOPE_BREAK_KINDS) {
        track_path_var(parsed, node, &mut path_vars, bindings);
        if let Some(param) = route_path_param(parsed, node, params, &path_vars, bindings) {
            let line = line_of(node);
            if !reported.contains(&line) {
                reported.push(line);
                findings.push(error_finding(
                    parsed,
                    node,
                    format!("unvalidated path join with route parameter '{param}'; {TRAVERSAL_FIX}"),
                ));
            }
        }
    }
}

pub fn scan_python_paths(parsed: &ParsedFile, bindings: &HashMap<String, String>, findings: &mut Vec<Finding>) {
    if !parsed.has_kind("decorated_definition") || !(parsed.text.contains("Path") || parsed.text.contains("join")) {
        return;
    }
    let decorated_nodes = parsed.nodes_of(&["decorated_definition"]);
    if decorated_nodes.is_empty() {
        return;
    }
    let has_web = bindings
        .values()
        .any(|target| WEB_FRAMEWORKS.contains(&target.split('.').next().unwrap_or("")));
    let mut module_paths: HashSet<String> = HashSet::new();
    for statement in module_statements(parsed.root()) {
        track_path_var(parsed, statement, &mut module_paths, bindings);
    }
    for decorated in decorated_nodes {
        let Some(function) = decorated
            .child_by_field_name("definition")
            .filter(|definition| definition.kind() == "function_definition")
        else {
            continue;
        };
        if !is_route_decorated(parsed, decorated, bindings, has_web) {
            continue;
        }
        let params = route_param_names(parsed, function);
        if !params.is_empty() && !has_py_containment(parsed, function, &params) {
            scan_route_body(parsed, function, &params, &module_paths, bindings, findings);
        }
    }
}
