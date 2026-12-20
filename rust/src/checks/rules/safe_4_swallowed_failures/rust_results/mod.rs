mod cleanup;

use tree_sitter::Node;

use crate::checks::boundaries::execution_a::common::compact_node;
use crate::checks::boundaries::execution_a::rust_imports::{
    RustResolver, method_call, root_call, single_argument, unwrap_parens,
};
use crate::syntax::ParsedFile;
use cleanup::is_cleanup_exemption;

const SYNC_FALLIBLE_CALLS: &[&str] = &[
    "std::fs::write",
    "std::fs::read",
    "std::fs::read_to_string",
    "std::fs::read_dir",
    "std::fs::read_link",
    "std::fs::remove_file",
    "std::fs::remove_dir",
    "std::fs::remove_dir_all",
    "std::fs::create_dir",
    "std::fs::create_dir_all",
    "std::fs::copy",
    "std::fs::rename",
    "std::fs::hard_link",
    "std::fs::soft_link",
    "std::fs::set_permissions",
    "std::fs::canonicalize",
    "std::fs::metadata",
    "std::fs::symlink_metadata",
    "std::fs::File::open",
    "std::fs::File::create",
    "std::fs::File::create_new",
    "std::io::copy",
    "std::env::set_current_dir",
    "std::net::TcpStream::connect",
    "std::net::TcpListener::bind",
    "std::net::UdpSocket::bind",
    "reqwest::blocking::get",
];

const ASYNC_FALLIBLE_CALLS: &[&str] = &[
    "tokio::fs::write",
    "tokio::fs::read",
    "tokio::fs::read_to_string",
    "tokio::fs::read_dir",
    "tokio::fs::read_link",
    "tokio::fs::remove_file",
    "tokio::fs::remove_dir",
    "tokio::fs::remove_dir_all",
    "tokio::fs::create_dir",
    "tokio::fs::create_dir_all",
    "tokio::fs::copy",
    "tokio::fs::rename",
    "tokio::fs::hard_link",
    "tokio::fs::symlink",
    "tokio::fs::set_permissions",
    "tokio::fs::canonicalize",
    "tokio::fs::metadata",
    "tokio::fs::symlink_metadata",
    "tokio::fs::File::open",
    "tokio::fs::File::create",
    "tokio::fs::File::create_new",
    "tokio::io::copy",
    "tokio::net::TcpStream::connect",
    "tokio::net::TcpListener::bind",
    "tokio::net::UdpSocket::bind",
    "reqwest::get",
];

fn classify_fallible_chain(resolver: &RustResolver<'_>, call: Node<'_>, awaited: bool) -> Option<&'static str> {
    let (_, method) = method_call(resolver.parsed(), call)?;
    if !matches!(method, "status" | "output" | "spawn" | "open" | "create" | "build") {
        return None;
    }
    let root = root_call(call)?;
    resolver.match_call(root, |root_name| match (root_name, method, awaited) {
        ("std::process::Command::new", "status" | "output" | "spawn", false) => Some("std::process::Command"),
        ("tokio::process::Command::new", "spawn", false) => Some("tokio::process::Command::spawn"),
        ("tokio::process::Command::new", "status" | "output", true) => Some("tokio::process::Command"),
        ("std::fs::OpenOptions::new" | "std::fs::File::options", "open", false) => Some("std::fs::OpenOptions::open"),
        ("tokio::fs::OpenOptions::new" | "tokio::fs::File::options", "open", true) => {
            Some("tokio::fs::OpenOptions::open")
        }
        ("std::fs::DirBuilder::new", "create", false) => Some("std::fs::DirBuilder::create"),
        (
            "reqwest::Client::builder"
            | "reqwest::ClientBuilder::new"
            | "reqwest::blocking::Client::builder"
            | "reqwest::blocking::ClientBuilder::new",
            "build",
            false,
        ) => Some("reqwest::ClientBuilder::build"),
        _ => None,
    })
}

fn unwrap_result_adapters<'tree>(parsed: &ParsedFile, mut expr: Node<'tree>) -> Option<Node<'tree>> {
    loop {
        expr = unwrap_parens(expr);
        let Some((recv, method)) = method_call(parsed, expr) else {
            return Some(expr);
        };
        if method == "inspect_err" {
            return None;
        }
        let unwrap_ok = method == "ok"
            && expr
                .child_by_field_name("arguments")
                .is_some_and(|args| args.named_child_count() == 0);
        if unwrap_ok || matches!(method, "context" | "with_context") {
            expr = recv;
            continue;
        }
        return Some(expr);
    }
}

fn match_fallible_call(resolver: &RustResolver<'_>, expr: Node<'_>, awaited: bool) -> Option<&'static str> {
    let table = if awaited {
        ASYNC_FALLIBLE_CALLS
    } else {
        SYNC_FALLIBLE_CALLS
    };
    resolver.match_call(expr, |resolved| table.iter().copied().find(|&item| item == resolved))
}

fn classify_fallible_expr(resolver: &RustResolver<'_>, expr: Node<'_>) -> Option<&'static str> {
    let parsed = resolver.parsed();
    let mut expr = unwrap_result_adapters(parsed, expr)?;
    let mut awaited = false;
    if expr.kind() == "await_expression" {
        awaited = true;
        expr = unwrap_parens(expr.named_child(0)?);
    }
    if expr.kind() != "call_expression" {
        return None;
    }
    match_fallible_call(resolver, expr, awaited).or_else(|| classify_fallible_chain(resolver, expr, awaited))
}

pub(super) fn is_exempt_ok_cleanup(
    resolver: &RustResolver<'_>,
    statement: Node<'_>,
    receiver: Option<Node<'_>>,
) -> bool {
    let Some(receiver) = receiver else {
        return false;
    };
    classify_fallible_expr(resolver, receiver)
        .is_some_and(|fallible| is_cleanup_exemption(resolver.parsed(), statement, fallible))
}

pub(super) fn rust_let_discard(resolver: &RustResolver<'_>, declaration: Node<'_>) -> Option<String> {
    let parsed = resolver.parsed();
    if parsed.text_of(declaration.child_by_field_name("pattern")) != Some("_") {
        return None;
    }
    let value = declaration.child_by_field_name("value")?;
    let fallible = classify_fallible_expr(resolver, value)?;
    if is_cleanup_exemption(parsed, declaration, fallible) {
        return None;
    }
    Some(format!(
        "'let _ = {}' discards a known fallible Result; handle the error or let it propagate",
        compact_node(parsed, value)
    ))
}

pub(super) fn rust_drop_discard(resolver: &RustResolver<'_>, call: Node<'_>) -> Option<String> {
    if !resolver.is_drop_call(call) {
        return None;
    }
    let argument = single_argument(call)?;
    let fallible = classify_fallible_expr(resolver, argument)?;
    let parsed = resolver.parsed();
    if is_cleanup_exemption(parsed, call, fallible) {
        return None;
    }
    Some(format!(
        "'{}' discards a known fallible Result; handle the error or let it propagate",
        compact_node(parsed, call)
    ))
}
