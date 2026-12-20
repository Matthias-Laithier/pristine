use tree_sitter::Node;

use super::patterns::{NETWORK, PROCESS, WorkSpec};
use crate::syntax::ParsedFile;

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

pub(super) fn work_for_call(parsed: &ParsedFile, call: Node<'_>) -> Option<WorkSpec> {
    let callee = callee(parsed, call);
    let network = callee.starts_with("reqwest::blocking::")
        || DIRECT_NETWORK.iter().any(|name| qualified(&callee, name))
        || chained_call(parsed, call, "Client::new", CLIENT_METHODS);
    if network {
        return Some(NETWORK);
    }
    chained_call(parsed, call, "Command::new", COMMAND_METHODS).then_some(PROCESS)
}

pub(super) fn qualified(callee: &str, name: &str) -> bool {
    callee == name || callee.strip_suffix(name).is_some_and(|prefix| prefix.ends_with("::"))
}

pub(super) fn named_call(parsed: &ParsedFile, call: Node<'_>, name: &str) -> bool {
    call.kind() == "call_expression" && qualified(&callee(parsed, call), name)
}

fn callee(parsed: &ParsedFile, call: Node<'_>) -> String {
    parsed
        .compact_text(call.child_by_field_name("function"))
        .trim_start_matches("::")
        .to_string()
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
