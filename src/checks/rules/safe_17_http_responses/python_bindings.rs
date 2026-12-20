use rustc_hash::FxHashSet;
use tree_sitter::Node;

use super::Clients;
use crate::checks::boundaries::execution_a::common::{self, Bindings, compact, unwrapped};
use crate::syntax::parsing::subtree_nodes;
use crate::syntax::python_scopes::{ancestors, named_parameter_groups};
use crate::syntax::{ParsedFile, named_children};

pub const HTTP_LIBRARIES: &[&str] = &["requests", "httpx", "aiohttp"];
pub const HTTP_METHODS: &[&str] = &["get", "post", "put", "patch", "delete", "head", "options", "request"];
const CLIENT_CONSTRUCTORS: &[&str] = &[
    "httpx.Client",
    "httpx.AsyncClient",
    "requests.Session",
    "aiohttp.ClientSession",
];
const UNWRAP_KINDS: &[&str] = &["await", "parenthesized_expression"];

pub fn owner_scope<'a>(node: Node<'a>, root: Node<'a>) -> Option<Node<'a>> {
    let scope = ancestors(node)
        .into_iter()
        .find(|parent| matches!(parent.kind(), "function_definition" | "lambda"))
        .unwrap_or(root);
    (scope.kind() != "lambda").then_some(scope)
}

fn is_client_constructor(parsed: &ParsedFile, node: Option<Node<'_>>, bindings: &Bindings) -> bool {
    let Some(call) = unwrapped(node, UNWRAP_KINDS) else {
        return false;
    };
    call.kind() == "call"
        && common::qualified(&compact(parsed, call.child_by_field_name("function")), bindings)
            .is_some_and(|qualified| CLIENT_CONSTRUCTORS.contains(&qualified.as_str()))
}

fn is_client_type(parsed: &ParsedFile, type_node: Option<Node<'_>>, bindings: &Bindings) -> bool {
    type_node.is_some_and(|type_node| {
        subtree_nodes(type_node).into_iter().any(|node| {
            matches!(node.kind(), "identifier" | "attribute")
                && CLIENT_CONSTRUCTORS.contains(
                    &common::qualified(parsed.node_text(node), bindings)
                        .unwrap_or_default()
                        .as_str(),
                )
        })
    })
}

pub struct BindingParts<'tree> {
    pub value: Option<Node<'tree>>,
    pub name: String,
}

pub fn binding_parts<'a>(parsed: &ParsedFile, node: Node<'a>) -> Option<BindingParts<'a>> {
    if node.kind() == "assignment" {
        let left = node
            .child_by_field_name("left")
            .filter(|left| left.kind() == "identifier")?;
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
    named_parameter_groups(&parsed.text, function)
        .into_iter()
        .filter(|(_, param)| matches!(param.kind(), "typed_parameter" | "typed_default_parameter"))
        .filter(|(_, param)| is_client_type(parsed, param.child_by_field_name("type"), bindings))
        .map(|(name, _)| name)
        .collect()
}

fn binding_client_name(parsed: &ParsedFile, node: Node<'_>, bindings: &Bindings) -> Option<String> {
    let parts = binding_parts(parsed, node)?;
    let is_client = is_client_constructor(parsed, parts.value, bindings)
        || (node.kind() == "assignment" && is_client_type(parsed, node.child_by_field_name("type"), bindings));
    is_client.then_some(parts.name)
}

pub fn client_vars_by_scope(
    parsed: &ParsedFile,
    bindings: &Bindings,
    binding_nodes: &[Node<'_>],
    root: Node<'_>,
) -> Clients {
    let mut clients = Clients::default();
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

pub fn is_http_call(
    parsed: &ParsedFile,
    node: Option<Node<'_>>,
    bindings: &Bindings,
    client_vars: &FxHashSet<String>,
) -> bool {
    let Some(call) = unwrapped(node, UNWRAP_KINDS).filter(|call| call.kind() == "call") else {
        return false;
    };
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

pub fn scope_clients(
    clients_by_scope: &Clients,
    scope: Node<'_>,
    root: Node<'_>,
    module: &FxHashSet<String>,
) -> FxHashSet<String> {
    match clients_by_scope.get(&scope.id()) {
        Some(own) if scope.id() != root.id() => module.union(own).cloned().collect(),
        _ => module.clone(),
    }
}
