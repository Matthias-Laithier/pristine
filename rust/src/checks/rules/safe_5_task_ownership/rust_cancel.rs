use tree_sitter::Node;

use super::CHECK_ID;
use super::rust_futures::{SpawnKind, classify_spawn_name};
use crate::checks::boundaries::execution_a::common::{self, compact};
use crate::checks::boundaries::execution_a::rust_imports::{
    RustResolver, call_function_node, method_call, nth_argument, resolves_to_let, single_argument, unwrap_parens,
};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::splat::advance;
use crate::syntax::{ParsedFile, line_of};

pub(super) fn classify_handle_spawn(resolver: &RustResolver<'_>, function: Node<'_>) -> Option<SpawnKind> {
    let kind = match resolver.parsed().text_of(function.child_by_field_name("field"))? {
        "spawn" => SpawnKind::TokioAsync,
        "spawn_blocking" => SpawnKind::TokioBlocking,
        _ => return None,
    };
    let receiver = unwrap_parens(function.child_by_field_name("value")?);
    if receiver.kind() != "call_expression" {
        return None;
    }
    resolver.match_call(receiver, |r| (r == "tokio::runtime::Handle::current").then_some(kind))
}

pub(super) fn classify_spawn_call(resolver: &RustResolver<'_>, call: Node<'_>) -> Option<SpawnKind> {
    let function = (call.kind() == "call_expression")
        .then(|| call_function_node(call))
        .flatten()?;
    if function.kind() == "field_expression" {
        classify_handle_spawn(resolver, function)
    } else {
        resolver.match_call_function(call, function, classify_spawn_name)
    }
}

fn let_decl_binding<'tree>(
    resolver: &RustResolver<'_>,
    child: Node<'tree>,
    name: &str,
) -> Option<Option<(Node<'tree>, SpawnKind)>> {
    if child.kind() != "let_declaration" {
        return None;
    }
    let parsed = resolver.parsed();
    let matches_name = child
        .child_by_field_name("pattern")
        .is_some_and(|pat| parsed.node_text(pat).trim_start_matches("mut ") == name);
    if !matches_name {
        return None;
    }
    let spawn = child
        .child_by_field_name("value")
        .map(unwrap_parens)
        .and_then(|value| classify_spawn_call(resolver, value))
        .map(|kind| (child, kind));
    Some(spawn)
}

fn latest_binding_in_block<'tree>(
    resolver: &RustResolver<'_>,
    block: Node<'tree>,
    before_byte: usize,
    name: &str,
) -> Option<Option<(Node<'tree>, SpawnKind)>> {
    let mut cursor = block.walk();
    let mut latest = None;
    for child in block.named_children(&mut cursor) {
        if child.end_byte() <= before_byte
            && let Some(binding) = let_decl_binding(resolver, child, name)
        {
            latest = Some(binding);
        }
    }
    latest
}

fn find_spawn_binding<'tree>(
    resolver: &RustResolver<'_>,
    ident: Node<'tree>,
    name: &str,
) -> Option<(Node<'tree>, Node<'tree>, SpawnKind)> {
    let (block, binding) = std::iter::successors(ident.parent(), |node| node.parent())
        .take_while(|node| !matches!(node.kind(), "function_item" | "closure_expression"))
        .filter(|node| node.kind() == "block")
        .find_map(|block| latest_binding_in_block(resolver, block, ident.start_byte(), name).map(|f| (block, f)))?;
    let (decl, kind) = binding?;
    resolves_to_let(resolver.parsed(), ident, decl, name).then_some((block, decl, kind))
}

fn is_abort_of(parsed: &ParsedFile, call: Node<'_>, name: &str) -> bool {
    method_call(parsed, call)
        .is_some_and(|(recv, method)| method == "abort" && parsed.node_text(unwrap_parens(recv)) == name)
}

fn aborted_before(parsed: &ParsedFile, scope: Node<'_>, name: &str, after_byte: usize, before_byte: usize) -> bool {
    let mut cursor = scope.walk();
    loop {
        let node = cursor.node();
        if node.kind() == "call_expression"
            && node.start_byte() >= after_byte
            && node.end_byte() <= before_byte
            && is_abort_of(parsed, node, name)
        {
            return true;
        }
        if !advance(&mut cursor) || cursor.node().start_byte() >= scope.end_byte() {
            return false;
        }
    }
}

fn drop_message(call_text: &str, name: &str, kind: SpawnKind) -> Option<String> {
    match kind {
        SpawnKind::Smol => None,
        SpawnKind::StdThread => Some(format!(
            "'{call_text}' drops a std::thread::JoinHandle, which detaches the OS thread without stopping it; join '{name}' or coordinate shutdown explicitly"
        )),
        SpawnKind::AsyncStd => Some(format!(
            "'{call_text}' drops an async_std::task::JoinHandle, which detaches the task instead of cancelling it; await '{name}.cancel()' or await '{name}'"
        )),
        SpawnKind::TokioBlocking => Some(format!(
            "'{call_text}' drops a spawn_blocking JoinHandle, detaching the blocking task (abort cannot stop it once started); await '{name}' or use cooperative cancellation"
        )),
        SpawnKind::TokioAsync => Some(format!(
            "'{call_text}' drops a JoinHandle without aborting it, which detaches the task instead of cancelling it; call '{name}.abort()' before dropping or await it"
        )),
    }
}

pub(super) fn drop_handle_finding_resolved(resolver: &RustResolver<'_>, call: Node<'_>) -> Option<Finding> {
    let parsed = resolver.parsed();
    let argument = unwrap_parens(single_argument(call)?);
    if argument.kind() != "identifier" {
        return None;
    }
    let name = parsed.node_text(argument);
    let (block, decl, kind) = find_spawn_binding(resolver, argument, name)?;
    if kind == SpawnKind::TokioAsync && aborted_before(parsed, block, name, decl.end_byte(), call.start_byte()) {
        return None;
    }
    let message = drop_message(&compact(parsed, Some(call)), name, kind)?;
    Some(common::check_finding!(parsed, line_of(call), Severity::Error, message))
}

fn timeout_handle_message(callee: &str, kind: SpawnKind) -> Option<String> {
    match kind {
        SpawnKind::Smol | SpawnKind::StdThread => None,
        SpawnKind::AsyncStd => Some(format!(
            "'{callee}(...)' times out an async_std::task::JoinHandle by value; on timeout the handle is dropped and the task keeps running detached — await the inner future directly or cancel the handle explicitly"
        )),
        SpawnKind::TokioBlocking => Some(format!(
            "'{callee}(...)' times out a spawn_blocking JoinHandle; on timeout the handle is dropped and the blocking task keeps running (abort cannot stop it once started) — use cooperative cancellation or bounded work"
        )),
        SpawnKind::TokioAsync => Some(format!(
            "'{callee}(...)' times out a JoinHandle by value; on timeout the handle is dropped and the spawned task keeps running detached — await the inner future directly or borrow '&mut handle' and abort on timeout"
        )),
    }
}

fn timeout_target_kind(resolver: &RustResolver<'_>, target: Node<'_>) -> Option<SpawnKind> {
    if let Some(kind) = classify_spawn_call(resolver, target) {
        return Some(kind);
    }
    let parsed = resolver.parsed();
    (target.kind() == "identifier")
        .then(|| find_spawn_binding(resolver, target, parsed.node_text(target)).map(|(_, _, kind)| kind))
        .flatten()
}

pub(super) fn timeout_join_handle_finding_resolved(resolver: &RustResolver<'_>, call: Node<'_>) -> Option<Finding> {
    let parsed = resolver.parsed();
    let target = nth_argument(call, 1)?;
    let kind = timeout_target_kind(resolver, target)?;
    let callee = compact(parsed, call.child_by_field_name("function"));
    let message = timeout_handle_message(&callee, kind)?;
    Some(common::check_finding!(parsed, line_of(call), Severity::Error, message))
}

#[cfg(test)]
#[path = "rust_cancel_tests.rs"]
mod tests;
