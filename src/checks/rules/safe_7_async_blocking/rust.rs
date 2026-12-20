use tree_sitter::Node;

use super::CHECK_ID;
use super::rust_runtime::{TOKIO_RUNTIME_CREATORS, block_on_finding};
use crate::checks::boundaries::execution_a::common::{self, compact};
use crate::checks::boundaries::execution_a::rust_imports::{RustResolver, call_function_node, is_non_production};
use crate::checks::definitions::FileVisitor;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::parsing::is_async;
use crate::syntax::{ParsedFile, line_of};

const RUST_IN_MEMORY_FS_CONSTRUCTORS: &[&str] = &[
    "std::fs::DirBuilder::new",
    "std::fs::OpenOptions::new",
    "std::fs::File::options",
    "std::fs::Permissions::from_mode",
];

const FREE_BLOCK_ON_CALLS: &[&str] = &[
    "futures::executor::block_on",
    "futures_executor::block_on",
    "futures_lite::future::block_on",
    "pollster::block_on",
    "async_std::task::block_on",
    "smol::block_on",
];

#[derive(Clone, Copy)]
enum BlockingKind {
    TokioRuntime,
    FreeBlockOn,
    SyncCall,
}

fn classify_blocking_call(resolved: &str) -> Option<BlockingKind> {
    if TOKIO_RUNTIME_CREATORS.contains(&resolved) {
        return Some(BlockingKind::TokioRuntime);
    }
    if FREE_BLOCK_ON_CALLS.contains(&resolved) {
        return Some(BlockingKind::FreeBlockOn);
    }
    let blocking = !RUST_IN_MEMORY_FS_CONSTRUCTORS.contains(&resolved)
        && (matches!(
            resolved,
            "std::thread::sleep" | "thread::sleep" | "std::process::Command::new"
        ) || resolved.starts_with("std::fs::")
            || resolved.starts_with("reqwest::blocking::"));
    blocking.then_some(BlockingKind::SyncCall)
}

fn is_spawn_blocking_call(parsed: &ParsedFile, call: Node<'_>) -> bool {
    let Some(function) = call.child_by_field_name("function") else {
        return false;
    };
    let text = parsed.node_text(function);
    if !text.contains("spawn_blocking") {
        return false;
    }
    compact(parsed, Some(function)).rsplit([':', '.']).next() == Some("spawn_blocking")
}

fn ancestor_async_state(node: Node<'_>) -> Option<bool> {
    match node.kind() {
        "async_block" => Some(true),
        "function_item" | "closure_expression" => Some(is_async(node)),
        _ => None,
    }
}

fn step_async_ancestor(
    parsed: &ParsedFile,
    ancestor: Node<'_>,
    has_spawn_blocking: bool,
    in_async: &mut bool,
) -> Option<bool> {
    if has_spawn_blocking && ancestor.kind() == "call_expression" && is_spawn_blocking_call(parsed, ancestor) {
        return Some(false);
    }
    let state = (!*in_async).then(|| ancestor_async_state(ancestor)).flatten()?;
    *in_async = state;
    (!state || !has_spawn_blocking).then_some(state)
}

fn in_async_not_spawn_blocking(parsed: &ParsedFile, call: Node<'_>, has_spawn_blocking: bool) -> bool {
    let mut in_async = false;
    let mut current = call.parent();
    while let Some(ancestor) = current {
        if let Some(done) = step_async_ancestor(parsed, ancestor, has_spawn_blocking, &mut in_async) {
            return done;
        }
        current = ancestor.parent();
    }
    in_async
}

fn blocking_message(callee: &str, kind: BlockingKind) -> String {
    match kind {
        BlockingKind::TokioRuntime => format!(
            "'{callee}' creates a Tokio runtime inside async code; reuse the current runtime or move blocking work into spawn_blocking"
        ),
        BlockingKind::FreeBlockOn => format!(
            "'{callee}' blocks the async executor with block_on; await the future directly or move the work into spawn_blocking"
        ),
        BlockingKind::SyncCall => {
            format!("'{callee}' blocks the async executor; await an async API or move the call into spawn_blocking")
        }
    }
}

struct RustBlockingVisitor<'a> {
    has_block_on: bool,
    has_spawn_blocking: bool,
    resolver: Option<RustResolver<'a>>,
    findings: Vec<Finding>,
}

impl<'a> RustBlockingVisitor<'a> {
    fn check_call(&mut self, parsed: &'a ParsedFile, call: Node<'_>) -> Option<Finding> {
        let function = call_function_node(call)?;
        if function.kind() == "field_expression" {
            if !self.has_block_on || parsed.text_of(function.child_by_field_name("field")) != Some("block_on") {
                return None;
            }
            if !in_async_not_spawn_blocking(parsed, call, self.has_spawn_blocking) {
                return None;
            }
            let resolver = self.resolver.get_or_insert_with(|| RustResolver::new(parsed));
            return (!resolver.in_test_scope(call))
                .then(|| block_on_finding(resolver, call, function))
                .flatten();
        }
        let resolver = self.resolver.get_or_insert_with(|| RustResolver::new(parsed));
        let kind = resolver.match_call_function(call, function, classify_blocking_call)?;
        if !in_async_not_spawn_blocking(parsed, call, self.has_spawn_blocking) || resolver.in_test_scope(call) {
            return None;
        }
        let callee = compact(parsed, call.child_by_field_name("function"));
        let message = blocking_message(&callee, kind);
        Some(common::check_finding!(parsed, line_of(call), Severity::Error, message))
    }
}

impl<'a> FileVisitor<'a> for RustBlockingVisitor<'a> {
    fn visit(&mut self, parsed: &'a ParsedFile, node: Node<'a>) {
        if let Some(hit) = self.check_call(parsed, node) {
            self.findings.push(hit);
        }
    }

    fn finish(self: Box<Self>, _parsed: &'a ParsedFile, out: &mut Vec<Finding>) {
        out.extend(self.findings);
    }
}

pub(super) fn start_rust_visitor<'a>(parsed: &'a ParsedFile) -> Option<Box<dyn FileVisitor<'a> + 'a>> {
    if is_non_production(parsed) {
        return None;
    }
    Some(Box::new(RustBlockingVisitor {
        has_block_on: parsed.text.contains("block_on"),
        has_spawn_blocking: parsed.text.contains("spawn_blocking"),
        resolver: None,
        findings: Vec::new(),
    }))
}
