use tree_sitter::Node;

use super::super::common::compact;
use super::Clients;
use crate::syntax::python_scopes::ancestors;
use crate::syntax::{FUNCTION_KINDS, ParsedFile, named_children};

const HTTP_METHODS: &[&str] = &["get", "post", "put", "patch", "delete", "head", "options", "request"];
const HTTP_ROOTS: &[&str] = &["reqwest", "ureq", "surf"];
const UNWRAP_KINDS: &[&str] = &[
    "try_expression",
    "await_expression",
    "parenthesized_expression",
    "reference_expression",
];
pub const STATUS_METHODS: &[&str] = &["error_for_status", "status"];

fn imports_client(parsed: &ParsedFile) -> bool {
    parsed.nodes_of(&["use_declaration"]).into_iter().any(|node| {
        matches!(
            compact(parsed, Some(node)).as_str(),
            "usereqwest::Client;" | "usereqwest::{Client};"
        )
    })
}

fn is_client_type(parsed: &ParsedFile, node: Option<Node<'_>>) -> bool {
    let kind = compact(parsed, node);
    kind.contains("reqwest::Client")
        || (imports_client(parsed) && matches!(kind.as_str(), "Client" | "&Client" | "&mutClient"))
}

fn is_client_value(parsed: &ParsedFile, node: Option<Node<'_>>) -> bool {
    let value = compact(parsed, node);
    value.contains("reqwest::Client")
        || (imports_client(parsed) && (value.starts_with("Client::new") || value.starts_with("Client::builder")))
}

pub fn owner_scope<'a>(node: Node<'a>, root: Node<'a>) -> Node<'a> {
    ancestors(node)
        .into_iter()
        .find(|parent| FUNCTION_KINDS.contains(&parent.kind()))
        .unwrap_or(root)
}

fn parameter_client(parsed: &ParsedFile, function: Node<'_>, parameter: Node<'_>, clients: &mut Clients) {
    if parameter.kind() != "parameter" || !is_client_type(parsed, parameter.child_by_field_name("type")) {
        return;
    }
    let Some(pattern) = parameter
        .child_by_field_name("pattern")
        .filter(|node| node.kind() == "identifier")
    else {
        return;
    };
    clients
        .entry(function.id())
        .or_default()
        .insert(parsed.node_text(pattern).to_string());
}

fn client_parameters(parsed: &ParsedFile, clients: &mut Clients) {
    for function in parsed.nodes_of(&["function_item"]) {
        let Some(parameters) = function.child_by_field_name("parameters") else {
            continue;
        };
        for parameter in named_children(parameters) {
            parameter_client(parsed, function, parameter, clients);
        }
    }
}

fn client_bindings(parsed: &ParsedFile, clients: &mut Clients) {
    let root = parsed.root();
    for node in parsed.nodes_of(&["let_declaration"]) {
        if !is_client_value(parsed, node.child_by_field_name("value")) {
            continue;
        }
        let Some(pattern) = node
            .child_by_field_name("pattern")
            .filter(|node| node.kind() == "identifier")
        else {
            continue;
        };
        clients
            .entry(owner_scope(node, root).id())
            .or_default()
            .insert(parsed.node_text(pattern).to_string());
    }
}

pub fn rust_clients(parsed: &ParsedFile) -> Clients {
    let mut clients = Clients::default();
    client_parameters(parsed, &mut clients);
    client_bindings(parsed, &mut clients);
    clients
}

fn known_client(clients: &Clients, scope: Node<'_>, root: Node<'_>, name: &str) -> bool {
    [scope.id(), root.id()]
        .into_iter()
        .any(|id| clients.get(&id).is_some_and(|names| names.contains(name)))
}

pub fn unwrap_expression(mut node: Node<'_>) -> Node<'_> {
    while UNWRAP_KINDS.contains(&node.kind()) {
        let Some(inner) = named_children(node).first().copied() else {
            break;
        };
        node = inner;
    }
    node
}

pub fn method_call<'a, 'tree>(parsed: &'a ParsedFile, node: Node<'tree>) -> Option<(Node<'tree>, &'a str)> {
    if node.kind() != "call_expression" {
        return None;
    }
    let mut function = node.child_by_field_name("function")?;
    while function.kind() == "generic_function" {
        function = function.child_by_field_name("function")?;
    }
    if function.kind() != "field_expression" {
        return None;
    }
    let receiver = function.child_by_field_name("value")?;
    let method = parsed.text_of(function.child_by_field_name("field"))?;
    Some((receiver, method))
}

fn is_one_shot(parsed: &ParsedFile, call: Node<'_>) -> bool {
    let callee = compact(parsed, call.child_by_field_name("function"));
    let callee = callee.trim_start_matches("::");
    HTTP_ROOTS.iter().any(|root| {
        callee
            .strip_prefix(root)
            .is_some_and(|rest| HTTP_METHODS.contains(&rest.trim_start_matches("::")))
    })
}

fn is_http_request(parsed: &ParsedFile, node: Node<'_>, scope: Node<'_>, root: Node<'_>, clients: &Clients) -> bool {
    let node = unwrap_expression(node);
    if node.kind() == "call_expression" && is_one_shot(parsed, node) {
        return true;
    }
    let Some((receiver, method)) = method_call(parsed, node) else {
        return false;
    };
    if HTTP_METHODS.contains(&method) {
        let receiver = unwrap_expression(receiver);
        let known = if receiver.kind() == "identifier" {
            known_client(clients, scope, root, parsed.node_text(receiver))
        } else {
            is_client_value(parsed, Some(receiver))
        };
        if known {
            return true;
        }
    }
    is_http_request(parsed, receiver, scope, root, clients)
}

pub fn response_status(
    parsed: &ParsedFile,
    node: Node<'_>,
    scope: Node<'_>,
    root: Node<'_>,
    clients: &Clients,
) -> Option<bool> {
    let node = unwrap_expression(node);
    if node.kind() == "call_expression" && is_one_shot(parsed, node) {
        return Some(false);
    }
    let (receiver, method) = method_call(parsed, node)?;
    if method == "send" {
        return is_http_request(parsed, receiver, scope, root, clients).then_some(false);
    }
    if STATUS_METHODS.contains(&method) {
        return response_status(parsed, receiver, scope, root, clients).map(|_| true);
    }
    None
}
