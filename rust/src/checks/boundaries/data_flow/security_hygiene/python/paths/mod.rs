mod roots;

use super::super::error_finding;
use super::routes::{WEB_FRAMEWORKS, is_route_decorated, route_param_names};
use crate::checks::boundaries::data_flow::common::push_line;
use crate::reports::findings::Finding;
use crate::syntax::calls::callee_of;
use crate::syntax::parsing::{module_statements, owned_nodes};
use crate::syntax::python_calls::qualified_callee;
use crate::syntax::{ParsedFile, named_children};
use roots::is_path_root;
use rustc_hash::FxHashSet;
use std::collections::HashMap;
use tree_sitter::Node;

const SCOPE_BREAK_KINDS: &[&str] = &["function_definition", "lambda"];
const TRAVERSAL_FIX: &str =
    "resolve the path and verify containment with is_relative_to(), startswith(), or os.path.commonpath()";
const MIN_JOIN_ARGS: usize = 2;
const PATH_JOIN_CALLS: &[&str] = &["os.path.join", "posixpath.join", "ntpath.join"];
const PATH_CTORS: &[&str] = &["Path", "pathlib.Path", "PurePath", "pathlib.PurePath"];

fn has_py_containment(parsed: &ParsedFile, function: Node<'_>, params: &FxHashSet<String>) -> bool {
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
    path_vars: &mut FxHashSet<String>,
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

fn module_path_vars(parsed: &ParsedFile, bindings: &HashMap<String, String>) -> FxHashSet<String> {
    let mut module_paths = FxHashSet::default();
    for statement in module_statements(parsed.root()) {
        track_path_var(parsed, statement, &mut module_paths, bindings);
    }
    module_paths
}

fn scan_route_body(
    parsed: &ParsedFile,
    function: Node<'_>,
    params: &FxHashSet<String>,
    module_paths: &FxHashSet<String>,
    bindings: &HashMap<String, String>,
    findings: &mut Vec<Finding>,
) {
    let mut path_vars = module_paths.clone();
    let mut reported: Vec<usize> = Vec::new();
    for node in owned_nodes(function, SCOPE_BREAK_KINDS) {
        track_path_var(parsed, node, &mut path_vars, bindings);
        if let Some(param) = route_path_param(parsed, node, params, &path_vars, bindings) {
            let message = format!("unvalidated path join with route parameter '{param}'; {TRAVERSAL_FIX}");
            push_line(findings, &mut reported, error_finding(parsed, node, message));
        }
    }
}

pub(super) fn scan_python_paths(parsed: &ParsedFile, bindings: &HashMap<String, String>, findings: &mut Vec<Finding>) {
    if !(parsed.text.contains("Path") || parsed.text.contains("join")) {
        return;
    }
    let decorated_nodes = parsed.nodes_of(&["decorated_definition"]);
    if decorated_nodes.is_empty() {
        return;
    }
    let has_web = bindings
        .values()
        .any(|target| WEB_FRAMEWORKS.contains(&target.split('.').next().unwrap_or("")));
    let module_paths = module_path_vars(parsed, bindings);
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

fn first_param_ref(parsed: &ParsedFile, nodes: &[Node<'_>], params: &FxHashSet<String>) -> Option<String> {
    nodes.iter().find_map(|argument| {
        (argument.kind() == "identifier")
            .then(|| parsed.node_text(*argument))
            .filter(|name| params.contains(*name))
            .map(str::to_string)
    })
}

fn binary_join_param(
    parsed: &ParsedFile,
    node: Node<'_>,
    params: &FxHashSet<String>,
    path_vars: &FxHashSet<String>,
    bindings: &HashMap<String, String>,
) -> Option<String> {
    let is_join = node.kind() == "binary_operator"
        && parsed.text_of(node.child_by_field_name("operator")) == Some("/")
        && is_path_root(parsed, node.child_by_field_name("left"), path_vars, bindings);
    if !is_join {
        return None;
    }
    let right = node.child_by_field_name("right");
    first_param_ref(parsed, &right.into_iter().collect::<Vec<_>>(), params)
}

fn call_join_param(
    parsed: &ParsedFile,
    node: Node<'_>,
    params: &FxHashSet<String>,
    bindings: &HashMap<String, String>,
) -> Option<String> {
    if node.kind() != "call" {
        return None;
    }
    let callee = callee_of(&parsed.text, node);
    let qualified = qualified_callee(&callee, bindings).unwrap_or_else(|| callee.to_string());
    let args: Vec<Node<'_>> = node
        .child_by_field_name("arguments")
        .map(named_children)
        .unwrap_or_default();
    let join_call = PATH_JOIN_CALLS.contains(&qualified.as_str()) || PATH_CTORS.contains(&qualified.as_str());
    if join_call && args.len() >= MIN_JOIN_ARGS {
        return first_param_ref(parsed, &args[1..], params);
    }
    if callee.ends_with(".joinpath") {
        return first_param_ref(parsed, &args, params);
    }
    None
}

pub(super) fn route_path_param(
    parsed: &ParsedFile,
    node: Node<'_>,
    params: &FxHashSet<String>,
    path_vars: &FxHashSet<String>,
    bindings: &HashMap<String, String>,
) -> Option<String> {
    binary_join_param(parsed, node, params, path_vars, bindings)
        .or_else(|| call_join_param(parsed, node, params, bindings))
}
