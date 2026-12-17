//! Python HTTP response status checks.

use rustc_hash::{FxHashMap, FxHashSet};
use tree_sitter::Node;

use super::super::common::{self, Bindings, compact, text};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::parsing::subtree_nodes;
use crate::syntax::python_scopes::ancestors;
use crate::syntax::{ParsedFile, line_of, named_children};

pub const CHECK_ID: &str = "SAFE-17";
const HTTP_LIBRARIES: &[&str] = &["requests", "httpx", "aiohttp"];
const CLIENT_CONSTRUCTORS: &[&str] = &[
    "httpx.Client",
    "httpx.AsyncClient",
    "requests.Session",
    "aiohttp.ClientSession",
];
const HTTP_METHODS: &[&str] = &["get", "post", "put", "patch", "delete", "head", "options", "request"];
const BODY_MEMBERS: &[&str] = &["json", "text", "content"];
const STATUS_CHECKS: &[&str] = &[
    "raise_for_status",
    "status_code",
    "status",
    "is_success",
    "is_error",
    "ok",
];
type ScopeReads = FxHashMap<usize, Vec<(String, (usize, String))>>;
const HTTP_FIX: &str = "check 'raise_for_status()' or 'status_code' before reading the response body";

fn unwrap(mut node: Option<Node<'_>>) -> Option<Node<'_>> {
    while let Some(current) = node {
        if !matches!(current.kind(), "await" | "parenthesized_expression") {
            return Some(current);
        }
        node = named_children(current).first().copied();
    }
    None
}

fn owner_scope<'a>(node: Node<'a>, root: Node<'a>) -> Option<Node<'a>> {
    let scope = ancestors(node)
        .into_iter()
        .find(|parent| matches!(parent.kind(), "function_definition" | "lambda"))
        .unwrap_or(root);
    (scope.kind() != "lambda").then_some(scope)
}

fn is_client_constructor(parsed: &ParsedFile, node: Option<Node<'_>>, bindings: &Bindings) -> bool {
    let Some(call) = unwrap(node) else {
        return false;
    };
    call.kind() == "call"
        && common::qualified(&compact(parsed, call.child_by_field_name("function")), bindings)
            .is_some_and(|qualified| CLIENT_CONSTRUCTORS.contains(&qualified.as_str()))
}

fn is_client_type(parsed: &ParsedFile, type_node: Option<Node<'_>>, bindings: &Bindings) -> bool {
    let Some(type_node) = type_node else {
        return false;
    };
    subtree_nodes(type_node).into_iter().any(|node| {
        matches!(node.kind(), "identifier" | "attribute")
            && common::qualified(parsed.node_text(node), bindings)
                .is_some_and(|qualified| CLIENT_CONSTRUCTORS.contains(&qualified.as_str()))
    })
}

struct BindingParts<'tree> {
    value: Option<Node<'tree>>,
    name: String,
}

fn binding_parts<'a>(parsed: &ParsedFile, node: Node<'a>) -> Option<BindingParts<'a>> {
    if node.kind() == "assignment" {
        let left = node.child_by_field_name("left")?;
        if left.kind() != "identifier" {
            return None;
        }
        return Some(BindingParts {
            value: node.child_by_field_name("right"),
            name: parsed.node_text(left).to_string(),
        });
    }
    let children = named_children(node);
    if children.len() < 2 {
        return None;
    }
    let target = named_children(children[1]).first().copied().unwrap_or(children[1]);
    if target.kind() != "identifier" {
        return None;
    }
    Some(BindingParts {
        value: Some(children[0]),
        name: parsed.node_text(target).to_string(),
    })
}

fn param_client_names(parsed: &ParsedFile, function: Node<'_>, bindings: &Bindings) -> Vec<String> {
    let Some(params) = function.child_by_field_name("parameters") else {
        return Vec::new();
    };
    let mut names = Vec::new();
    for param in named_children(params) {
        if !matches!(param.kind(), "typed_parameter" | "typed_default_parameter") {
            continue;
        }
        let name_node = param.child_by_field_name("name").or_else(|| {
            named_children(param)
                .into_iter()
                .find(|child| child.kind() == "identifier")
        });
        let Some(name_node) = name_node else {
            continue;
        };
        if name_node.kind() == "identifier" && is_client_type(parsed, param.child_by_field_name("type"), bindings) {
            names.push(parsed.node_text(name_node).to_string());
        }
    }
    names
}

fn binding_client_name(parsed: &ParsedFile, node: Node<'_>, bindings: &Bindings) -> Option<String> {
    let parts = binding_parts(parsed, node)?;
    let is_client = is_client_constructor(parsed, parts.value, bindings)
        || (node.kind() == "assignment" && is_client_type(parsed, node.child_by_field_name("type"), bindings));
    is_client.then_some(parts.name)
}

fn client_vars_by_scope(
    parsed: &ParsedFile,
    bindings: &Bindings,
    binding_nodes: &[Node<'_>],
    root: Node<'_>,
) -> FxHashMap<usize, FxHashSet<String>> {
    let mut clients: FxHashMap<usize, FxHashSet<String>> = FxHashMap::default();
    if !parsed.text.contains("Client") && !parsed.text.contains("Session") {
        return clients;
    }
    for function in parsed.nodes_of(&["function_definition"]) {
        clients
            .entry(function.id())
            .or_default()
            .extend(param_client_names(parsed, function, bindings));
    }
    for node in binding_nodes {
        let Some(name) = binding_client_name(parsed, *node, bindings) else {
            continue;
        };
        let Some(scope) = owner_scope(*node, root) else {
            continue;
        };
        clients.entry(scope.id()).or_default().insert(name);
    }
    clients
}

fn is_http_call(
    parsed: &ParsedFile,
    node: Option<Node<'_>>,
    bindings: &Bindings,
    client_vars: &FxHashSet<String>,
) -> bool {
    let Some(call) = unwrap(node) else {
        return false;
    };
    if call.kind() != "call" {
        return false;
    }
    let callee = compact(parsed, call.child_by_field_name("function"));
    if let Some((receiver, method)) = callee.rsplit_once('.')
        && client_vars.contains(receiver)
        && HTTP_METHODS.contains(&method)
    {
        return true;
    }
    let Some(qualified) = common::qualified(&callee, bindings) else {
        return false;
    };
    let (module, method) = qualified.rsplit_once('.').unwrap_or(("", ""));
    HTTP_LIBRARIES.contains(&module.split('.').next().unwrap_or("")) && HTTP_METHODS.contains(&method)
}

fn scope_clients(
    clients_by_scope: &FxHashMap<usize, FxHashSet<String>>,
    scope: Node<'_>,
    root: Node<'_>,
    module_clients: &FxHashSet<String>,
) -> FxHashSet<String> {
    match clients_by_scope.get(&scope.id()) {
        None => module_clients.clone(),
        Some(_) if scope.id() == root.id() => module_clients.clone(),
        Some(own) => module_clients.union(own).cloned().collect(),
    }
}

fn inline_read_finding(
    parsed: &ParsedFile,
    node: Node<'_>,
    member: &str,
    object: Option<Node<'_>>,
    bindings: &Bindings,
    client_vars: &FxHashSet<String>,
) -> Option<Finding> {
    if !BODY_MEMBERS.contains(&member) || !is_http_call(parsed, object, bindings, client_vars) {
        return None;
    }
    Some(common::finding(
        parsed,
        CHECK_ID,
        line_of(node),
        Severity::Error,
        format!("reads HTTP response '.{member}' without checking status; {HTTP_FIX}"),
    ))
}

fn scan_attributes(
    parsed: &ParsedFile,
    bindings: &Bindings,
    clients_by_scope: &FxHashMap<usize, FxHashSet<String>>,
    responses: &FxHashMap<usize, FxHashSet<String>>,
) -> Vec<Finding> {
    let root = parsed.root();
    let module_clients = clients_by_scope.get(&root.id()).cloned().unwrap_or_default();
    let mut checked: FxHashMap<usize, FxHashSet<String>> = FxHashMap::default();
    let mut first_read: ScopeReads = FxHashMap::default();
    let mut findings = Vec::new();
    for node in parsed.nodes_of(&["attribute"]) {
        let member = text(parsed, node.child_by_field_name("attribute"));
        if !BODY_MEMBERS.contains(&member) && !STATUS_CHECKS.contains(&member) {
            continue;
        }
        let Some(scope) = owner_scope(node, root) else {
            continue;
        };
        let object = node.child_by_field_name("object");
        let clients = scope_clients(clients_by_scope, scope, root, &module_clients);
        if let Some(finding) = inline_read_finding(parsed, node, member, object, bindings, &clients) {
            findings.push(finding);
        }
        let Some(object) = object else {
            continue;
        };
        if object.kind() != "identifier" {
            continue;
        }
        let name = parsed.node_text(object);
        if !responses.get(&scope.id()).is_some_and(|names| names.contains(name)) {
            continue;
        }
        if STATUS_CHECKS.contains(&member) {
            checked.entry(scope.id()).or_default().insert(name.to_string());
            continue;
        }
        let reads = first_read.entry(scope.id()).or_default();
        if !reads.iter().any(|(known, _)| known == name) {
            reads.push((name.to_string(), (line_of(node), member.to_string())));
        }
    }
    for (scope, mut reads) in first_read {
        reads.sort_by(|left, right| left.0.cmp(&right.0));
        for (name, (line, member)) in reads {
            if checked.get(&scope).is_some_and(|names| names.contains(&name)) {
                continue;
            }
            findings.push(common::finding(
                parsed,
                CHECK_ID,
                line,
                Severity::Error,
                format!(
                    "reads '{name}.{member}' without checking '{name}.raise_for_status()' or '{name}.status_code'; {HTTP_FIX}"
                ),
            ));
        }
    }
    findings
}

pub fn python_http_responses(parsed: &ParsedFile) -> Vec<Finding> {
    let bindings = common::python_bindings(parsed);
    if !bindings
        .values()
        .any(|target| HTTP_LIBRARIES.contains(&target.split('.').next().unwrap_or("")))
    {
        return Vec::new();
    }
    let root = parsed.root();
    let binding_nodes = parsed.nodes_of(&["assignment", "as_pattern"]);
    let clients_by_scope = client_vars_by_scope(parsed, &bindings, &binding_nodes, root);
    let module_clients = clients_by_scope.get(&root.id()).cloned().unwrap_or_default();
    let mut responses: FxHashMap<usize, FxHashSet<String>> = FxHashMap::default();
    for node in &binding_nodes {
        let Some(parts) = binding_parts(parsed, *node) else {
            continue;
        };
        let Some(scope) = owner_scope(*node, root) else {
            continue;
        };
        let clients = scope_clients(&clients_by_scope, scope, root, &module_clients);
        if is_http_call(parsed, parts.value, &bindings, &clients) {
            responses.entry(scope.id()).or_default().insert(parts.name);
        }
    }
    let mut findings = scan_attributes(parsed, &bindings, &clients_by_scope, &responses);
    findings.sort_by_key(|finding| finding.line);
    findings
}
