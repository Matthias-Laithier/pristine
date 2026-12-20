use tree_sitter::Node;

use super::sqlx_queries::chain_root_sqlx_query;
use super::tx_scope::{expr_refs_ident, scan_block};
use crate::checks::boundaries::backend::common::{Finding, LOOPS_CHECK_ID, ParsedFile, error, line_of};
use crate::checks::boundaries::backend::rust_support::{
    RustBindings, RustScopes, first_string, function_node, in_test_scope, method,
};
use crate::syntax::parsing::subtree_nodes;

const WRITE_PREFIXES: &[&str] = &["INSERT", "UPDATE", "DELETE"];

pub(super) fn uncommitted_tx_findings(parsed: &ParsedFile, scopes: &RustScopes) -> Vec<Finding> {
    parsed
        .nodes_of(&["let_declaration"])
        .into_iter()
        .filter_map(|decl| uncommitted_tx_finding(parsed, decl, scopes.for_node(decl)))
        .collect()
}

fn uncommitted_tx_finding(parsed: &ParsedFile, decl: Node<'_>, bindings: &RustBindings) -> Option<Finding> {
    if in_test_scope(parsed, decl) || !bindings.has_root(&["sqlx"]) {
        return None;
    }
    let tx_name = tx_binding_name(parsed, decl)?;
    let block = decl.parent().filter(|parent| parent.kind() == "block")?;
    let mut has_write = false;
    let handled = scan_block(parsed, block, decl.end_byte(), tx_name, &mut |call| {
        classify_tx_call(parsed, call, tx_name, bindings, &mut has_write)
    });
    (has_write && !handled).then(|| {
        error(
            parsed,
            line_of(decl),
            LOOPS_CHECK_ID,
            format!(
                "SQLx transaction '{tx_name}' executes writes without calling '.commit()'; uncommitted transactions are rolled back on drop"
            ),
        )
    })
}

fn tx_binding_name<'a>(parsed: &'a ParsedFile, decl: Node<'_>) -> Option<&'a str> {
    let value = decl.child_by_field_name("value")?;
    let has_begin = subtree_nodes(value)
        .into_iter()
        .any(|node| node.kind() == "call_expression" && method(parsed, node).as_deref() == Some("begin"));
    if !has_begin {
        return None;
    }
    let pattern = decl.child_by_field_name("pattern")?;
    if pattern.kind() == "identifier" {
        return Some(parsed.node_text(pattern));
    }
    if pattern.kind() == "mut_pattern" {
        return subtree_nodes(pattern)
            .into_iter()
            .find(|node| node.kind() == "identifier")
            .map(|node| parsed.node_text(node));
    }
    None
}

fn classify_tx_call(
    parsed: &ParsedFile,
    call: Node<'_>,
    tx_name: &str,
    bindings: &RustBindings,
    has_write: &mut bool,
) -> bool {
    let Some(name) = method(parsed, call) else {
        return false;
    };
    if matches!(name.as_str(), "commit" | "rollback") && receiver_is_ident(parsed, call, tx_name) {
        return true;
    }
    if is_tx_write_call(parsed, call, &name, tx_name, bindings) {
        *has_write = true;
    }
    false
}

fn receiver_is_ident(parsed: &ParsedFile, call: Node<'_>, name: &str) -> bool {
    function_node(call)
        .and_then(|function| function.child_by_field_name("value"))
        .is_some_and(|receiver| receiver.kind() == "identifier" && parsed.node_text(receiver) == name)
}

fn receiver_is_tx_executor(parsed: &ParsedFile, call: Node<'_>, tx_name: &str) -> bool {
    let Some(receiver) = function_node(call).and_then(|function| function.child_by_field_name("value")) else {
        return false;
    };
    if receiver.kind() == "identifier" && parsed.node_text(receiver) == tx_name {
        return true;
    }
    receiver.kind() == "call_expression"
        && method(parsed, receiver).as_deref() == Some("as_mut")
        && receiver_is_ident(parsed, receiver, tx_name)
}

fn is_awaited(node: Node<'_>) -> bool {
    let mut current = node;
    while let Some(parent) = current.parent() {
        match parent.kind() {
            "parenthesized_expression" => current = parent,
            "await_expression" => return true,
            _ => return false,
        }
    }
    false
}

fn is_literal_write_sql(sql: &str) -> bool {
    let upper = sql.trim_start().to_ascii_uppercase();
    WRITE_PREFIXES.iter().any(|prefix| {
        upper
            .strip_prefix(prefix)
            .is_some_and(|rest| rest.starts_with(char::is_whitespace))
    })
}

fn is_tx_write_call(
    parsed: &ParsedFile,
    call: Node<'_>,
    method_name: &str,
    tx_name: &str,
    bindings: &RustBindings,
) -> bool {
    if !matches!(method_name, "execute" | "fetch_one" | "fetch_all" | "fetch_optional") || !is_awaited(call) {
        return false;
    }
    if method_name == "execute"
        && receiver_is_tx_executor(parsed, call, tx_name)
        && first_string(parsed, call).is_some_and(is_literal_write_sql)
    {
        return true;
    }
    let refs_tx = call
        .child_by_field_name("arguments")
        .is_some_and(|args| expr_refs_ident(parsed, args, tx_name));
    if !refs_tx {
        return false;
    }
    chain_root_sqlx_query(parsed, call, bindings)
        .and_then(|root| first_string(parsed, root))
        .is_some_and(is_literal_write_sql)
}
