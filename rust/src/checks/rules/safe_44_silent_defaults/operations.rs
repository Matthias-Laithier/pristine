use tree_sitter::Node;

use crate::checks::core::rust_quality::{callee_path, method_call_parts, unwrap_parens};
use crate::syntax::{ParsedFile, named_children};

const FALLIBLE_SCOPED_CALLS: &[&str] = &[
    "fs::read",
    "fs::read_to_string",
    "fs::write",
    "fs::metadata",
    "fs::read_dir",
    "File::open",
    "File::create",
    "serde_json::from_str",
    "serde_json::from_slice",
    "serde_json::from_value",
    "serde_json::from_reader",
    "toml::from_str",
    "serde_yaml::from_str",
    "bincode::deserialize",
    "String::from_utf8",
    "str::from_utf8",
    "Url::parse",
    "Uri::from_str",
    "IpAddr::from_str",
    "SocketAddr::from_str",
    "TryFrom::try_from",
];

const FALLIBLE_ZERO_ARG_METHODS: &[&str] = &["parse", "try_into", "lock", "read", "write"];
const FALLIBLE_ONE_ARG_METHODS: &[&str] = &["read_to_string", "read_to_end", "write_all"];
const COMMAND_METHODS: &[&str] = &["output", "status"];

pub(super) fn peel_ok_and_await<'a>(parsed: &'a ParsedFile, mut node: Node<'a>) -> Node<'a> {
    while let Some(next) = peel_step(parsed, unwrap_parens(node)) {
        node = next;
    }
    unwrap_parens(node)
}

fn peel_step<'a>(parsed: &'a ParsedFile, node: Node<'a>) -> Option<Node<'a>> {
    match node.kind() {
        "await_expression" => node.named_child(0),
        "call_expression" => {
            let (receiver, method, args, _) = method_call_parts(parsed, node)?;
            (method == "ok" && args.named_child_count() == 0).then_some(receiver)
        }
        _ => None,
    }
}

pub(super) fn fallible_operation_name<'a>(parsed: &'a ParsedFile, node: Node<'a>) -> Option<&'a str> {
    if node.kind() != "call_expression" {
        return None;
    }
    if let Some(path) = matching_scoped_fallible(parsed, node) {
        return Some(path);
    }
    let (receiver, method, args, _) = method_call_parts(parsed, node)?;
    let arity = args.named_child_count();
    if arity == 0 && FALLIBLE_ZERO_ARG_METHODS.contains(&method) {
        return Some(method);
    }
    if arity == 1 && FALLIBLE_ONE_ARG_METHODS.contains(&method) {
        return Some(method);
    }
    (arity == 0 && COMMAND_METHODS.contains(&method) && parsed.node_text(receiver).contains("Command::new"))
        .then_some(method)
}

fn matching_scoped_fallible<'a>(parsed: &'a ParsedFile, call: Node<'a>) -> Option<&'a str> {
    let (path, _) = callee_path(parsed, call)?;
    FALLIBLE_SCOPED_CALLS
        .iter()
        .any(|candidate| path == *candidate || path.ends_with(&format!("::{candidate}")))
        .then_some(path)
}

pub(super) fn input_identifier<'a>(parsed: &'a ParsedFile, call: Node<'a>) -> Option<&'a str> {
    if let Some((receiver, _, _, _)) = method_call_parts(parsed, call) {
        return base_identifier(parsed, receiver);
    }
    let args = call.child_by_field_name("arguments")?;
    if args.named_child_count() != 1 {
        return None;
    }
    base_identifier(parsed, args.named_child(0)?)
}

fn base_identifier<'a>(parsed: &'a ParsedFile, mut node: Node<'a>) -> Option<&'a str> {
    while let Some(next) = peel_reference(unwrap_parens(node)) {
        node = next;
    }
    let base = unwrap_parens(node);
    (base.kind() == "identifier").then(|| parsed.node_text(base))
}

fn peel_reference(node: Node<'_>) -> Option<Node<'_>> {
    (node.kind() == "reference_expression")
        .then(|| node.child_by_field_name("value").or_else(|| node.named_child(0)))
        .flatten()
}

pub(super) fn expr_references_ident(parsed: &ParsedFile, node: Node<'_>, ident: &str) -> bool {
    if node.kind() == "identifier" {
        return parsed.node_text(node) == ident;
    }
    named_children(node)
        .into_iter()
        .any(|child| expr_references_ident(parsed, child, ident))
}
