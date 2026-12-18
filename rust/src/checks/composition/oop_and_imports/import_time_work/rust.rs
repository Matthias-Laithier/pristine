use tree_sitter::Node;

use super::patterns::{NETWORK, PROCESS, WorkSpec};
use super::rust_macro;
use super::scan::{Hit, render};
use super::{attribute_nodes, excluded_scope, module_level};
use crate::reports::findings::Finding;
use crate::syntax::{Language, ParsedFile, line_of};

const CLIENT_METHODS: &[&str] = &["get", "post", "send"];
const COMMAND_METHODS: &[&str] = &["output", "status", "spawn"];
const DIRECT_NETWORK: &[&str] = &[
    "TcpStream::connect",
    "UdpSocket::bind",
    "PgPool::connect",
    "SqlitePool::connect",
    "Connection::open",
    "Client::connect",
    "redis::Client::open",
];

pub(super) fn check(parsed: &ParsedFile) -> Vec<Finding> {
    if parsed.language != Language::Rust || parsed.is_test || !prefilter(parsed) {
        return Vec::new();
    }
    let mut hits = call_hits(parsed);
    hits.extend(rust_macro::hits(parsed));
    render(parsed, hits)
}

fn prefilter(parsed: &ParsedFile) -> bool {
    ["static ", "lazy_static!", "ctor"]
        .iter()
        .any(|hint| parsed.text.contains(hint))
}

fn call_hits(parsed: &ParsedFile) -> Vec<Hit> {
    parsed
        .nodes_of(&["call_expression"])
        .into_iter()
        .filter(|call| in_initializer(parsed, *call))
        .filter(|call| !excluded_scope(parsed, *call))
        .filter_map(|call| {
            let work = work_for_call(parsed, call)?;
            Some((call.start_byte(), line_of(call), work))
        })
        .collect()
}

fn work_for_call(parsed: &ParsedFile, call: Node<'_>) -> Option<WorkSpec> {
    let callee = callee(parsed, call);
    let network = callee.starts_with("reqwest::blocking::")
        || DIRECT_NETWORK.iter().any(|name| qualified(&callee, name))
        || chained_call(parsed, call, "Client::new", CLIENT_METHODS);
    if network {
        return Some(NETWORK);
    }
    chained_call(parsed, call, "Command::new", COMMAND_METHODS).then_some(PROCESS)
}

fn callee(parsed: &ParsedFile, call: Node<'_>) -> String {
    parsed
        .compact_text(call.child_by_field_name("function"))
        .trim_start_matches("::")
        .to_string()
}

fn qualified(callee: &str, name: &str) -> bool {
    callee == name || callee.strip_suffix(name).is_some_and(|prefix| prefix.ends_with("::"))
}

fn named_call(parsed: &ParsedFile, call: Node<'_>, name: &str) -> bool {
    call.kind() == "call_expression" && qualified(&callee(parsed, call), name)
}

fn chained_call(parsed: &ParsedFile, call: Node<'_>, root: &str, methods: &[&str]) -> bool {
    let mut current = call;
    while let Some((receiver, method)) = method_call(parsed, current) {
        if !methods.contains(&method) {
            return false;
        }
        current = receiver;
    }
    named_call(parsed, current, root)
}

fn method_call<'tree, 'text>(parsed: &'text ParsedFile, call: Node<'tree>) -> Option<(Node<'tree>, &'text str)> {
    let function = call.child_by_field_name("function")?;
    if function.kind() != "field_expression" {
        return None;
    }
    let method = parsed.node_text(function.child_by_field_name("field")?);
    let receiver = function.child_by_field_name("value")?;
    (receiver.kind() == "call_expression").then_some((receiver, method))
}

fn in_initializer(parsed: &ParsedFile, call: Node<'_>) -> bool {
    lazy_scope(parsed, call) || ctor_scope(parsed, call)
}

fn lazy_scope(parsed: &ParsedFile, call: Node<'_>) -> bool {
    let mut current = call.parent();
    let mut closure_seen = false;
    while let Some(node) = current {
        match node.kind() {
            "static_item" => return lazy_static_item(parsed, node),
            "function_item" | "macro_invocation" | "macro_invocation_item" => return false,
            "closure_expression" if !closure_seen && lazy_closure(parsed, node) => closure_seen = true,
            "closure_expression" | "async_block" => return false,
            _ => {}
        }
        current = node.parent();
    }
    false
}

fn lazy_static_item(parsed: &ParsedFile, item: Node<'_>) -> bool {
    if !module_level(item) {
        return false;
    }
    let (Some(kind), Some(value)) = (item.child_by_field_name("type"), item.child_by_field_name("value")) else {
        return false;
    };
    lazy_lock_type(parsed, kind) && named_call(parsed, value, "LazyLock::new")
}

fn lazy_lock_type(parsed: &ParsedFile, node: Node<'_>) -> bool {
    let text = parsed.compact_text(Some(node));
    let base = text.split('<').next().unwrap_or("").trim_start_matches("::");
    qualified(base, "LazyLock")
}

fn lazy_closure(parsed: &ParsedFile, node: Node<'_>) -> bool {
    node.parent()
        .filter(|parent| parent.kind() == "arguments")
        .and_then(|parent| parent.parent())
        .is_some_and(|call| named_call(parsed, call, "LazyLock::new"))
}

fn ctor_scope(parsed: &ParsedFile, call: Node<'_>) -> bool {
    let mut current = call.parent();
    while let Some(node) = current {
        match node.kind() {
            "function_item" => return is_ctor(parsed, node) && module_level(node),
            "closure_expression" | "async_block" => return false,
            _ => {}
        }
        current = node.parent();
    }
    false
}

fn is_ctor(parsed: &ParsedFile, function: Node<'_>) -> bool {
    attribute_nodes(function).into_iter().any(|attribute| {
        matches!(
            parsed.compact_text(Some(attribute)).as_ref(),
            "#[ctor::ctor]" | "#[::ctor::ctor]"
        )
    })
}
