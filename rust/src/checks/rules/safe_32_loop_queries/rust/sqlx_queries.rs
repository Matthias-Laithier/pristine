use tree_sitter::Node;

use crate::checks::boundaries::backend::common::ParsedFile;
use crate::checks::boundaries::backend::rust_support::{RustBindings, callee, function_node};

const SQLX_QUERY_PATHS: &[&str] = &[
    "sqlx::query",
    "sqlx::query_as",
    "sqlx::query_scalar",
    "sqlx::query_with",
    "sqlx::query_as_with",
    "sqlx::query_scalar_with",
    "sqlx::query_file",
    "sqlx::query_file_as",
    "sqlx::query_file_scalar",
    "sqlx::query_unchecked",
    "sqlx::query_as_unchecked",
    "sqlx::query_scalar_unchecked",
    "sqlx::query_file_unchecked",
    "sqlx::query_file_as_unchecked",
    "sqlx::query_file_scalar_unchecked",
];

pub(super) fn sqlx_query_path(raw: &str, bindings: &RustBindings) -> bool {
    bindings.matches_any(raw.trim_end_matches('!'), SQLX_QUERY_PATHS)
}

pub(super) fn is_sqlx_query(parsed: &ParsedFile, node: Node<'_>, bindings: &RustBindings) -> bool {
    sqlx_query_path(&callee(parsed, node), bindings)
}

pub(super) fn chain_root_sqlx_query<'tree>(
    parsed: &ParsedFile,
    mut current: Node<'tree>,
    bindings: &RustBindings,
) -> Option<Node<'tree>> {
    loop {
        let function = function_node(current)?;
        if function.kind() != "field_expression" {
            return is_sqlx_query(parsed, current, bindings).then_some(current);
        }
        let receiver = function.child_by_field_name("value")?;
        if receiver.kind() == "macro_invocation" {
            return is_sqlx_query(parsed, receiver, bindings).then_some(receiver);
        }
        if receiver.kind() != "call_expression" {
            return None;
        }
        current = receiver;
    }
}
