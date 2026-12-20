use std::sync::LazyLock;

use aho_corasick::AhoCorasick;
use memchr::memmem;
use tree_sitter::Node;

use super::common::{fast_callee, finding};
use crate::checks::testing::{RustTestRanges, in_drop_impl};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::{ParsedFile, is_in_rust_test_scope};

const SETUP_MENTIONS: &[&str] = &["fs::", "File::create", "symlink"];
const KNOWN_FALLIBLE_SETUP: &[&str] = &[
    "std::fs::write",
    "fs::write",
    "tokio::fs::write",
    "async_std::fs::write",
    "std::fs::create_dir",
    "fs::create_dir",
    "tokio::fs::create_dir",
    "async_std::fs::create_dir",
    "std::fs::create_dir_all",
    "fs::create_dir_all",
    "tokio::fs::create_dir_all",
    "async_std::fs::create_dir_all",
    "std::fs::copy",
    "fs::copy",
    "tokio::fs::copy",
    "async_std::fs::copy",
    "std::fs::rename",
    "fs::rename",
    "tokio::fs::rename",
    "async_std::fs::rename",
    "std::fs::hard_link",
    "fs::hard_link",
    "tokio::fs::hard_link",
    "std::fs::File::create",
    "fs::File::create",
    "File::create",
    "tokio::fs::File::create",
    "async_std::fs::File::create",
    "std::fs::File::create_new",
    "fs::File::create_new",
    "File::create_new",
    "std::os::unix::fs::symlink",
    "tokio::fs::symlink",
];
const SETUP_FIX: &str = "unwrap, expect, or propagate with '?' so setup failures do not hide behind the test";

static SETUP_MENTIONS_AC: LazyLock<Option<AhoCorasick>> = LazyLock::new(|| AhoCorasick::new(SETUP_MENTIONS).ok());

pub(super) fn has_setup_mention(bytes: &[u8]) -> bool {
    SETUP_MENTIONS_AC.as_ref().is_none_or(|ac| ac.is_match(bytes))
}

pub(super) fn scope_has_setup_mention(bytes: &[u8], scope: &RustTestRanges) -> bool {
    let has_discard = memmem::find(bytes, b"let").is_some()
        || (memchr::memchr(b'.', bytes).is_some() && memmem::find(bytes, b"ok").is_some());
    if !has_setup_mention(bytes) || !has_discard {
        return false;
    }
    match scope {
        RustTestRanges::WholeFile | RustTestRanges::Fallback => true,
        RustTestRanges::Ranges(ranges) => ranges.iter().any(|&(s, e)| has_setup_mention(&bytes[s..e])),
    }
}

fn ok_receiver<'tree>(parsed: &ParsedFile, node: Node<'tree>) -> Option<Node<'tree>> {
    if node.kind() != "call_expression" {
        return None;
    }
    let function = node.child_by_field_name("function")?;
    if function.kind() != "field_expression" || parsed.text_of(function.child_by_field_name("field")) != Some("ok") {
        return None;
    }
    let empty_args = node
        .child_by_field_name("arguments")
        .is_some_and(|args| args.named_child_count() == 0);
    empty_args.then(|| function.child_by_field_name("value")).flatten()
}

fn unwrap_setup_call<'tree>(parsed: &ParsedFile, mut expr: Node<'tree>) -> Option<Node<'tree>> {
    loop {
        if expr.kind() == "await_expression" {
            expr = expr.named_child(0)?;
            continue;
        }
        if expr.kind() == "parenthesized_expression" && expr.named_child_count() == 1 {
            expr = expr.named_child(0)?;
            continue;
        }
        if let Some(receiver) = ok_receiver(parsed, expr) {
            expr = receiver;
            continue;
        }
        return (expr.kind() == "call_expression").then_some(expr);
    }
}

fn discarded_setup_call<'tree>(parsed: &ParsedFile, node: Node<'tree>) -> Option<Node<'tree>> {
    match node.kind() {
        "let_declaration" => {
            if parsed.text_of(node.child_by_field_name("pattern")) != Some("_")
                || node.child_by_field_name("type").is_some()
            {
                return None;
            }
            unwrap_setup_call(parsed, node.child_by_field_name("value")?)
        }
        "expression_statement" => {
            let expr = node.named_child(0)?;
            let receiver = ok_receiver(parsed, expr)?;
            unwrap_setup_call(parsed, receiver)
        }
        _ => None,
    }
}

pub(super) fn setup_finding_in_scope(parsed: &ParsedFile, node: Node<'_>) -> Option<Finding> {
    let slice = &parsed.bytes()[node.start_byte()..node.end_byte()];
    if !has_setup_mention(slice) {
        return None;
    }
    let call = discarded_setup_call(parsed, node)?;
    let raw = fast_callee(parsed, call);
    let callee = raw.trim_start_matches("::");
    if !KNOWN_FALLIBLE_SETUP.contains(&callee) || !is_in_rust_test_scope(parsed, node) || in_drop_impl(parsed, node) {
        return None;
    }
    Some(finding(
        parsed,
        node,
        Severity::Warning,
        format!("ignored fallible test setup '{callee}()'; {SETUP_FIX}"),
    ))
}
