use tree_sitter::Node;

use crate::syntax::parsing::typed_subtree_nodes;
use crate::syntax::{COMMENT_KINDS, ParsedFile, is_in_rust_test_scope, named_children};

enum ScopeHit<'tree> {
    Value(Node<'tree>),
    Shadowed,
    Missing,
}

pub(super) fn is_comment(kind: &str) -> bool {
    COMMENT_KINDS.contains(&kind) || kind == "doc_comment"
}

pub(super) fn call_arguments<'tree>(call: Node<'tree>) -> Vec<Node<'tree>> {
    call.child_by_field_name("arguments")
        .map(|args| {
            named_children(args)
                .into_iter()
                .filter(|child| !is_comment(child.kind()))
                .collect()
        })
        .unwrap_or_default()
}

fn pattern_binds(parsed: &ParsedFile, pattern: Option<Node<'_>>, name: &str) -> bool {
    let Some(pattern) = pattern else {
        return false;
    };
    typed_subtree_nodes(pattern, &["identifier"])
        .into_iter()
        .any(|ident| parsed.node_text(ident) == name)
}

fn function_params_bind(parsed: &ParsedFile, func: Node<'_>, name: &str) -> bool {
    let Some(params) = func.child_by_field_name("parameters") else {
        return false;
    };
    named_children(params)
        .into_iter()
        .any(|param| pattern_binds(parsed, param.child_by_field_name("pattern"), name))
}

fn closure_params_bind(parsed: &ParsedFile, closure: Node<'_>, name: &str) -> bool {
    let Some(params) = closure.child_by_field_name("parameters") else {
        return false;
    };
    named_children(params).into_iter().any(|param| {
        let target = param.child_by_field_name("pattern").unwrap_or(param);
        pattern_binds(parsed, Some(target), name)
    })
}

fn let_condition_binds(parsed: &ParsedFile, condition: Option<Node<'_>>, name: &str) -> bool {
    let Some(cond) = condition else {
        return false;
    };
    typed_subtree_nodes(cond, &["let_condition"])
        .into_iter()
        .any(|let_cond| pattern_binds(parsed, let_cond.child_by_field_name("pattern"), name))
}

fn block_assigns(parsed: &ParsedFile, block: Node<'_>, name: &str) -> bool {
    typed_subtree_nodes(block, &["assignment_expression", "compound_assignment_expr"])
        .into_iter()
        .filter_map(|expr| expr.child_by_field_name("left"))
        .any(|left| left.kind() == "identifier" && parsed.node_text(left) == name)
}

fn let_binding_hit<'tree>(parsed: &ParsedFile, node: Node<'tree>, name: &str) -> ScopeHit<'tree> {
    let Some(pattern) = node.child_by_field_name("pattern") else {
        return ScopeHit::Missing;
    };
    if !pattern_binds(parsed, Some(pattern), name) {
        return ScopeHit::Missing;
    }
    let is_mutable = named_children(node)
        .into_iter()
        .any(|child| child.kind() == "mutable_specifier");
    if pattern.kind() != "identifier" || is_mutable {
        return ScopeHit::Shadowed;
    }
    node.child_by_field_name("value")
        .map_or(ScopeHit::Shadowed, ScopeHit::Value)
}

fn item_const_hit<'tree>(parsed: &ParsedFile, node: Node<'tree>, name: &str) -> ScopeHit<'tree> {
    if is_in_rust_test_scope(parsed, node)
        || node.child_by_field_name("name").map(|n| parsed.node_text(n)) != Some(name)
    {
        return ScopeHit::Missing;
    }
    node.child_by_field_name("value")
        .map_or(ScopeHit::Shadowed, ScopeHit::Value)
}

fn statement_hit<'tree>(parsed: &ParsedFile, child: Node<'tree>, name: &str) -> ScopeHit<'tree> {
    match child.kind() {
        "let_declaration" => let_binding_hit(parsed, child, name),
        "const_item" | "static_item" => item_const_hit(parsed, child, name),
        _ => ScopeHit::Missing,
    }
}

fn block_lookup<'tree>(parsed: &ParsedFile, block: Node<'tree>, name: &str, before_byte: usize) -> ScopeHit<'tree> {
    let mut hit = ScopeHit::Missing;
    for child in named_children(block) {
        if child.start_byte() >= before_byte {
            break;
        }
        let next = statement_hit(parsed, child, name);
        if !matches!(next, ScopeHit::Missing) {
            hit = next;
        }
    }
    if matches!(hit, ScopeHit::Value(_)) && block_assigns(parsed, block, name) {
        return ScopeHit::Shadowed;
    }
    hit
}

fn module_const_lookup<'tree>(parsed: &ParsedFile, container: Node<'tree>, name: &str) -> ScopeHit<'tree> {
    let mut matches = named_children(container).into_iter().filter(|child| {
        matches!(child.kind(), "const_item" | "static_item")
            && !is_in_rust_test_scope(parsed, *child)
            && child.child_by_field_name("name").map(|n| parsed.node_text(n)) == Some(name)
    });
    let Some(first) = matches.next() else {
        return ScopeHit::Missing;
    };
    if matches.next().is_some() {
        return ScopeHit::Shadowed;
    }
    first
        .child_by_field_name("value")
        .map_or(ScopeHit::Shadowed, ScopeHit::Value)
}

fn is_mod_declaration_list(scope: Node<'_>) -> bool {
    scope.kind() == "declaration_list" && scope.parent().is_some_and(|parent| parent.kind() == "mod_item")
}

fn scope_hit<'tree>(parsed: &ParsedFile, scope: Node<'tree>, name: &str, before_byte: usize) -> ScopeHit<'tree> {
    match scope.kind() {
        "block" => block_lookup(parsed, scope, name, before_byte),
        "source_file" => module_const_lookup(parsed, scope, name),
        "declaration_list" if is_mod_declaration_list(scope) => match module_const_lookup(parsed, scope, name) {
            ScopeHit::Missing => ScopeHit::Shadowed,
            hit => hit,
        },
        "function_item" if function_params_bind(parsed, scope, name) => ScopeHit::Shadowed,
        "closure_expression" if closure_params_bind(parsed, scope, name) => ScopeHit::Shadowed,
        "match_arm" | "for_expression" if pattern_binds(parsed, scope.child_by_field_name("pattern"), name) => {
            ScopeHit::Shadowed
        }
        "if_expression" | "while_expression"
            if let_condition_binds(parsed, scope.child_by_field_name("condition"), name) =>
        {
            ScopeHit::Shadowed
        }
        _ => ScopeHit::Missing,
    }
}

pub(super) fn lookup_lexical<'tree>(parsed: &ParsedFile, ident: Node<'tree>) -> Option<Node<'tree>> {
    let name = parsed.node_text(ident);
    let before_byte = ident.start_byte();
    let mut current = ident.parent();
    while let Some(scope) = current {
        match scope_hit(parsed, scope, name, before_byte) {
            ScopeHit::Value(value) => return Some(value),
            ScopeHit::Shadowed => return None,
            ScopeHit::Missing => current = scope.parent(),
        }
    }
    None
}
