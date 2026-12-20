use tree_sitter::Node;

use crate::checks::boundaries::execution_a::rust_imports::{
    RustResolver, is_inside_tokio_timeout, nth_argument, resolves_to_let, unwrap_parens,
};
use crate::syntax::ParsedFile;
use crate::syntax::splat::advance;

fn future_let_binding<'a, 'tree>(
    parsed: &'a ParsedFile,
    decl: Node<'tree>,
    call: Node<'tree>,
) -> Option<(Node<'tree>, Node<'tree>, &'a str)> {
    let block = decl.parent().filter(|parent| parent.kind() == "block")?;
    let pattern = decl.child_by_field_name("pattern")?;
    let name = parsed.node_text(pattern).trim_start_matches("mut ").trim();
    if name.is_empty() || name == "_" {
        return None;
    }
    let value = unwrap_parens(decl.child_by_field_name("value")?);
    let is_future = value.id() == call.id() || value.kind() == "async_block";
    is_future.then_some((block, decl, name))
}

fn is_timeout_passing_ident(resolver: &RustResolver<'_>, call: Node<'_>, decl: Node<'_>, name: &str) -> bool {
    let parsed = resolver.parsed();
    let is_timeout = resolver
        .match_call(call, |r| {
            matches!(r, "tokio::time::timeout" | "tokio::time::timeout_at").then_some(())
        })
        .is_some();
    is_timeout
        && nth_argument(call, 1).is_some_and(|second| {
            second.kind() == "identifier"
                && parsed.node_text(second) == name
                && resolves_to_let(parsed, second, decl, name)
        })
}

fn ident_passed_to_timeout(resolver: &RustResolver<'_>, block: Node<'_>, decl: Node<'_>, name: &str) -> bool {
    let mut cursor = block.walk();
    loop {
        let node = cursor.node();
        if node.kind() == "call_expression"
            && node.start_byte() >= decl.end_byte()
            && node.end_byte() <= block.end_byte()
            && is_timeout_passing_ident(resolver, node, decl, name)
        {
            return true;
        }
        if !advance(&mut cursor) || cursor.node().start_byte() >= block.end_byte() {
            return false;
        }
    }
}

pub(super) fn bounded_by_tokio_timeout(resolver: &RustResolver<'_>, call: Node<'_>) -> bool {
    let parsed = resolver.parsed();
    if !parsed.text.contains("timeout") {
        return false;
    }
    if is_inside_tokio_timeout(parsed, call) {
        return true;
    }
    std::iter::successors(call.parent(), |node| node.parent())
        .take_while(|node| !matches!(node.kind(), "function_item" | "closure_expression"))
        .filter(|node| node.kind() == "let_declaration")
        .any(|decl| {
            future_let_binding(parsed, decl, call)
                .is_some_and(|(block, d, name)| ident_passed_to_timeout(resolver, block, d, name))
        })
}
