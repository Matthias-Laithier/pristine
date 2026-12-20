use tree_sitter::Node;

use super::CHECK_ID;
use crate::checks::boundaries::execution_a::common::{self, compact};
use crate::checks::boundaries::execution_a::rust_imports::{RustResolver, root_call, unwrap_parens};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::{ParsedFile, line_of, named_children};

pub(super) const TOKIO_RUNTIME_CREATORS: &[&str] = &[
    "tokio::runtime::Runtime::new",
    "tokio::runtime::Builder::new_current_thread",
    "tokio::runtime::Builder::new_multi_thread",
];

fn unwrap_smart_pointer<'tree>(parsed: &ParsedFile, node: Node<'tree>) -> Node<'tree> {
    if node.kind() != "generic_type" {
        return node;
    }
    let wrapper = compact(parsed, node.child_by_field_name("type"));
    let is_wrapper = matches!(
        wrapper.trim_start_matches("::"),
        "Arc" | "std::sync::Arc" | "alloc::sync::Arc" | "Box" | "std::boxed::Box"
    );
    if !is_wrapper {
        return node;
    }
    node.child_by_field_name("type_arguments")
        .and_then(|args| named_children(args).into_iter().next())
        .unwrap_or(node)
}

fn unwrap_runtime_type<'tree>(parsed: &ParsedFile, mut node: Node<'tree>) -> Node<'tree> {
    loop {
        if node.kind() == "reference_type" {
            let Some(inner) = node.child_by_field_name("type") else {
                return node;
            };
            node = inner;
            continue;
        }
        let next = unwrap_smart_pointer(parsed, node);
        if next.id() == node.id() {
            return node;
        }
        node = next;
    }
}

fn is_tokio_runtime_type(resolver: &RustResolver<'_>, type_node: Node<'_>) -> bool {
    let parsed = resolver.parsed();
    let inner = unwrap_runtime_type(parsed, type_node);
    let base = compact(parsed, Some(inner));
    resolver
        .match_path(inner, &base, base.starts_with("::"), true, |resolved| {
            matches!(resolved, "tokio::runtime::Runtime" | "tokio::runtime::Handle").then_some(())
        })
        .is_some()
}

fn is_tokio_runtime_expr(resolver: &RustResolver<'_>, expr: Node<'_>) -> bool {
    let Some(root) = root_call(expr) else {
        return false;
    };
    resolver
        .match_call(root, |resolved| {
            (resolved == "tokio::runtime::Handle::current" || TOKIO_RUNTIME_CREATORS.contains(&resolved)).then_some(())
        })
        .is_some()
}

fn let_decl_is_runtime(resolver: &RustResolver<'_>, child: Node<'_>, name: &str) -> Option<bool> {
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
    let by_type = child
        .child_by_field_name("type")
        .is_some_and(|ty| is_tokio_runtime_type(resolver, ty));
    let by_value = child
        .child_by_field_name("value")
        .is_some_and(|val| is_tokio_runtime_expr(resolver, val));
    Some(by_type || by_value)
}

fn block_runtime_binding(resolver: &RustResolver<'_>, block: Node<'_>, before_byte: usize, name: &str) -> Option<bool> {
    let mut cursor = block.walk();
    let children: Vec<Node<'_>> = block
        .named_children(&mut cursor)
        .filter(|child| child.end_byte() <= before_byte)
        .collect();
    children
        .into_iter()
        .rev()
        .find_map(|child| let_decl_is_runtime(resolver, child, name))
}

fn param_is_runtime(resolver: &RustResolver<'_>, func: Node<'_>, name: &str) -> bool {
    let parsed = resolver.parsed();
    let Some(params) = func.child_by_field_name("parameters") else {
        return false;
    };
    named_children(params).into_iter().any(|param| {
        param.kind() == "parameter"
            && param
                .child_by_field_name("pattern")
                .is_some_and(|pat| parsed.node_text(pat) == name)
            && param
                .child_by_field_name("type")
                .is_some_and(|ty| is_tokio_runtime_type(resolver, ty))
    })
}

fn ident_is_tokio_runtime(resolver: &RustResolver<'_>, node: Node<'_>, name: &str) -> bool {
    let mut current = node.parent();
    while let Some(ancestor) = current {
        if ancestor.kind() == "block"
            && let Some(bound) = block_runtime_binding(resolver, ancestor, node.start_byte(), name)
        {
            return bound;
        }
        if ancestor.kind() == "function_item" {
            return param_is_runtime(resolver, ancestor, name);
        }
        current = ancestor.parent();
    }
    false
}

fn block_on_message(parsed: &ParsedFile, call: Node<'_>) -> Finding {
    let callee = compact(parsed, call.child_by_field_name("function"));
    common::check_finding!(
        parsed,
        line_of(call),
        Severity::Error,
        format!(
            "'{callee}' blocks the async executor with block_on; await the future directly or move the work into spawn_blocking"
        ),
    )
}

enum RootRuntime {
    Creator,
    CurrentHandle,
}

fn classify_root_runtime(resolved: &str) -> Option<RootRuntime> {
    if TOKIO_RUNTIME_CREATORS.contains(&resolved) {
        Some(RootRuntime::Creator)
    } else if resolved == "tokio::runtime::Handle::current" {
        Some(RootRuntime::CurrentHandle)
    } else {
        None
    }
}

pub(super) fn block_on_finding(resolver: &RustResolver<'_>, call: Node<'_>, function: Node<'_>) -> Option<Finding> {
    let parsed = resolver.parsed();
    let receiver = unwrap_parens(function.child_by_field_name("value")?);
    if let Some(root) = root_call(receiver)
        && let Some(kind) = resolver.match_call(root, classify_root_runtime)
    {
        return match kind {
            RootRuntime::Creator => None,
            RootRuntime::CurrentHandle => Some(block_on_message(parsed, call)),
        };
    }
    (receiver.kind() == "identifier" && ident_is_tokio_runtime(resolver, call, parsed.node_text(receiver)))
        .then(|| block_on_message(parsed, call))
}
