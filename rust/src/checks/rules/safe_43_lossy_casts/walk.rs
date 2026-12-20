use tree_sitter::Node;

use super::bindings::extractor_num_type;
use super::eval::cast_finding;
use super::scope::{LexicalScopes, bind_closure_params, bind_pattern_shadow};
use super::types::NumType;
use crate::checks::core::rust_quality::is_in_test;
use crate::reports::findings::Finding;
use crate::syntax::{ParsedFile, named_children};

pub(super) fn walk_lexical<'a>(
    parsed: &'a ParsedFile,
    node: Node<'a>,
    boundary_fn: bool,
    scopes: &mut LexicalScopes<'a>,
    findings: &mut Vec<Finding>,
) {
    if node.kind() == "function_item"
        || (matches!(node.kind(), "let_declaration" | "type_cast_expression") && is_in_test(parsed, node))
    {
        return;
    }
    match node.kind() {
        "let_declaration" => walk_let(parsed, node, boundary_fn, scopes, findings),
        "closure_expression" => walk_closure(parsed, node, boundary_fn, scopes, findings),
        "block" | "match_arm" | "for_expression" | "while_expression" | "loop_expression" | "if_expression" => {
            walk_scoped(parsed, node, boundary_fn, scopes, findings);
        }
        "type_cast_expression" => {
            if let Some(finding) = cast_finding(parsed, node, boundary_fn, scopes) {
                findings.push(finding);
            }
            walk_children(parsed, node, boundary_fn, scopes, findings);
        }
        _ => walk_children(parsed, node, boundary_fn, scopes, findings),
    }
}

fn walk_children<'a>(
    parsed: &'a ParsedFile,
    node: Node<'a>,
    boundary_fn: bool,
    scopes: &mut LexicalScopes<'a>,
    findings: &mut Vec<Finding>,
) {
    for child in named_children(node) {
        walk_lexical(parsed, child, boundary_fn, scopes, findings);
    }
}

fn walk_let<'a>(
    parsed: &'a ParsedFile,
    decl: Node<'a>,
    boundary_fn: bool,
    scopes: &mut LexicalScopes<'a>,
    findings: &mut Vec<Finding>,
) {
    if let Some(value) = decl.child_by_field_name("value") {
        walk_lexical(parsed, value, boundary_fn, scopes, findings);
    }
    let Some(pattern) = decl.child_by_field_name("pattern") else {
        return;
    };
    if pattern.kind() != "identifier" {
        bind_pattern_shadow(parsed, pattern, scopes);
        return;
    }
    let binding = decl
        .child_by_field_name("value")
        .and_then(|v| extractor_num_type(parsed, v))
        .map(|ty| (ty, true))
        .or_else(|| {
            decl.child_by_field_name("type")
                .and_then(|t| NumType::parse(parsed.node_text(t)))
                .map(|ty| (ty, false))
        });
    scopes.bind(parsed.node_text(pattern), binding);
}

fn walk_closure<'a>(
    parsed: &'a ParsedFile,
    closure: Node<'a>,
    boundary_fn: bool,
    scopes: &mut LexicalScopes<'a>,
    findings: &mut Vec<Finding>,
) {
    scopes.push();
    bind_closure_params(parsed, closure, scopes);
    if let Some(body) = closure.child_by_field_name("body") {
        walk_lexical(parsed, body, boundary_fn, scopes, findings);
    }
    scopes.pop();
}

fn walk_scoped<'a>(
    parsed: &'a ParsedFile,
    node: Node<'a>,
    boundary_fn: bool,
    scopes: &mut LexicalScopes<'a>,
    findings: &mut Vec<Finding>,
) {
    scopes.push();
    if let Some(pattern) = node.child_by_field_name("pattern") {
        bind_pattern_shadow(parsed, pattern, scopes);
    }
    for child in named_children(node) {
        if child.kind() == "else_clause" {
            scopes.pop();
            walk_lexical(parsed, child, boundary_fn, scopes, findings);
            return;
        }
        walk_scoped_child(parsed, child, boundary_fn, scopes, findings);
    }
    scopes.pop();
}

fn walk_scoped_child<'a>(
    parsed: &'a ParsedFile,
    child: Node<'a>,
    boundary_fn: bool,
    scopes: &mut LexicalScopes<'a>,
    findings: &mut Vec<Finding>,
) {
    if child.kind() == "let_chain" {
        for part in named_children(child) {
            walk_scoped_child(parsed, part, boundary_fn, scopes, findings);
        }
        return;
    }
    if child.kind() != "let_condition" {
        walk_lexical(parsed, child, boundary_fn, scopes, findings);
        return;
    }
    if let Some(value) = child.child_by_field_name("value") {
        walk_lexical(parsed, value, boundary_fn, scopes, findings);
    }
    if let Some(pattern) = child.child_by_field_name("pattern") {
        bind_pattern_shadow(parsed, pattern, scopes);
    }
}
