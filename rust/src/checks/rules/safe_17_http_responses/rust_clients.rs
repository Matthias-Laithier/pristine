use tree_sitter::Node;

use super::Clients;
use crate::checks::boundaries::execution_a::common::compact;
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

pub struct RustClientEnv {
    pub clients: Clients,
    pub has_client_import: bool,
}

fn imports_client(parsed: &ParsedFile) -> bool {
    parsed.text.contains("reqwest")
        && parsed.nodes_of(&["use_declaration"]).into_iter().any(|node| {
            matches!(
                compact(parsed, Some(node)).as_str(),
                "usereqwest::Client;" | "usereqwest::{Client};"
            )
        })
}

fn is_client_type(parsed: &ParsedFile, node: Option<Node<'_>>, has_client_import: bool) -> bool {
    node.filter(|n| parsed.node_text(*n).contains("Client"))
        .is_some_and(|n| {
            let kind = compact(parsed, Some(n));
            kind.contains("reqwest::Client")
                || (has_client_import && matches!(kind.as_str(), "Client" | "&Client" | "&mutClient"))
        })
}

fn is_client_value(parsed: &ParsedFile, node: Option<Node<'_>>, has_client_import: bool) -> bool {
    node.filter(|n| parsed.node_text(*n).contains("Client"))
        .is_some_and(|n| {
            let value = compact(parsed, Some(n));
            value.contains("reqwest::Client")
                || (has_client_import && (value.starts_with("Client::new") || value.starts_with("Client::builder")))
        })
}

pub fn owner_scope<'a>(node: Node<'a>, root: Node<'a>) -> Node<'a> {
    std::iter::successors(node.parent(), |current| current.parent())
        .find(|parent| FUNCTION_KINDS.contains(&parent.kind()))
        .unwrap_or(root)
}

fn record_client_pattern(parsed: &ParsedFile, node: Node<'_>, scope_id: usize, clients: &mut Clients) {
    if let Some(pattern) = node
        .child_by_field_name("pattern")
        .filter(|node| node.kind() == "identifier")
    {
        clients
            .entry(scope_id)
            .or_default()
            .insert(parsed.node_text(pattern).to_string());
    }
}

fn client_parameters(parsed: &ParsedFile, env: &mut RustClientEnv) {
    for function in parsed.nodes_of(&["function_item"]) {
        let Some(parameters) = function.child_by_field_name("parameters") else {
            continue;
        };
        let params = named_children(parameters).into_iter().filter(|param| {
            param.kind() == "parameter"
                && is_client_type(parsed, param.child_by_field_name("type"), env.has_client_import)
        });
        for param in params {
            record_client_pattern(parsed, param, function.id(), &mut env.clients);
        }
    }
}

fn client_bindings(parsed: &ParsedFile, env: &mut RustClientEnv) {
    let root = parsed.root();
    for node in parsed.nodes_of(&["let_declaration"]) {
        if is_client_value(parsed, node.child_by_field_name("value"), env.has_client_import) {
            record_client_pattern(parsed, node, owner_scope(node, root).id(), &mut env.clients);
        }
    }
}

pub fn rust_clients(parsed: &ParsedFile) -> RustClientEnv {
    let has_client = parsed.text.contains("Client");
    let mut env = RustClientEnv {
        clients: Clients::default(),
        has_client_import: has_client && imports_client(parsed),
    };
    if has_client {
        client_parameters(parsed, &mut env);
        client_bindings(parsed, &mut env);
    }
    env
}

fn known_client(clients: &Clients, scope: Node<'_>, root: Node<'_>, name: &str) -> bool {
    [scope.id(), root.id()]
        .into_iter()
        .any(|id| clients.get(&id).is_some_and(|names| names.contains(name)))
}

pub fn unwrap_expression(mut node: Node<'_>) -> Node<'_> {
    while UNWRAP_KINDS.contains(&node.kind()) {
        let Some(inner) = node.named_child(0) else {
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

pub fn is_one_shot(parsed: &ParsedFile, call: Node<'_>) -> bool {
    let Some(function) = call
        .child_by_field_name("function")
        .filter(|node| HTTP_ROOTS.iter().any(|root| parsed.node_text(*node).contains(root)))
    else {
        return false;
    };
    let callee = compact(parsed, Some(function));
    let callee = callee.trim_start_matches("::");
    HTTP_ROOTS.iter().any(|root| {
        callee
            .strip_prefix(root)
            .is_some_and(|rest| HTTP_METHODS.contains(&rest.trim_start_matches("::")))
    })
}

fn is_http_request(parsed: &ParsedFile, node: Node<'_>, scope: Node<'_>, root: Node<'_>, env: &RustClientEnv) -> bool {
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
            known_client(&env.clients, scope, root, parsed.node_text(receiver))
        } else {
            is_client_value(parsed, Some(receiver), env.has_client_import)
        };
        if known {
            return true;
        }
    }
    is_http_request(parsed, receiver, scope, root, env)
}

pub fn response_status(
    parsed: &ParsedFile,
    node: Node<'_>,
    scope: Node<'_>,
    root: Node<'_>,
    env: &RustClientEnv,
) -> Option<bool> {
    let node = unwrap_expression(node);
    if node.kind() == "call_expression" && is_one_shot(parsed, node) {
        return Some(false);
    }
    let (receiver, method) = method_call(parsed, node)?;
    if method == "send" {
        return is_http_request(parsed, receiver, scope, root, env).then_some(false);
    }
    if STATUS_METHODS.contains(&method) {
        return response_status(parsed, receiver, scope, root, env).map(|_| true);
    }
    None
}
