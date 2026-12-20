use tree_sitter::Node;

use crate::syntax::{ParsedFile, named_children};

pub(super) fn binding_identifier<'a>(parsed: &'a ParsedFile, binding: Node<'_>) -> Option<&'a str> {
    let pattern = binding.child_by_field_name("pattern")?;
    let ident = match pattern.kind() {
        "identifier" => pattern,
        "mut_pattern" => named_children(pattern)
            .into_iter()
            .find(|child| child.kind() == "identifier")?,
        _ => return None,
    };
    let name = parsed.node_text(ident);
    (name != "_").then_some(name)
}

pub(super) fn assignment_node(stmt: Node<'_>) -> Option<Node<'_>> {
    match stmt.kind() {
        "assignment_expression" => Some(stmt),
        "expression_statement" => stmt
            .named_child(0)
            .filter(|expr| expr.kind() == "assignment_expression"),
        _ => None,
    }
}

pub(super) fn transfer_owner<'a>(parsed: &'a ParsedFile, stmt: Node<'_>, moved: &str, owners: &mut Vec<&'a str>) {
    if let Some(new_name) = binding_identifier(parsed, stmt) {
        owners.retain(|owner| *owner != moved);
        if !owners.contains(&new_name) {
            owners.push(new_name);
        }
    }
}

pub(super) fn transfer_assignment_owner<'a>(
    parsed: &'a ParsedFile,
    assign: Node<'_>,
    moved: &str,
    owners: &mut Vec<&'a str>,
) -> bool {
    let Some(left) = assign.child_by_field_name("left") else {
        return true;
    };
    if left.kind() == "wildcard_pattern" || (left.kind() == "identifier" && parsed.node_text(left) == "_") {
        return false;
    }
    if left.kind() == "identifier" {
        let target = parsed.node_text(left);
        owners.retain(|owner| *owner != moved);
        if !owners.contains(&target) {
            owners.push(target);
        }
    }
    true
}

pub(super) fn container_moved_owner<'a>(parsed: &ParsedFile, expr: Node<'_>, owners: &[&'a str]) -> Option<&'a str> {
    match expr.kind() {
        "identifier" => owners.iter().copied().find(|owner| *owner == parsed.node_text(expr)),
        "parenthesized_expression" => expr
            .named_child(0)
            .and_then(|inner| container_moved_owner(parsed, inner, owners)),
        "tuple_expression" | "array_expression" => named_children(expr)
            .into_iter()
            .find_map(|item| container_moved_owner(parsed, item, owners)),
        "struct_expression" => expr
            .child_by_field_name("body")
            .and_then(|body| struct_moved_owner(parsed, body, owners)),
        _ => None,
    }
}

fn struct_moved_owner<'a>(parsed: &ParsedFile, body: Node<'_>, owners: &[&'a str]) -> Option<&'a str> {
    named_children(body)
        .into_iter()
        .find_map(|field| struct_field_moved_owner(parsed, field, owners))
}

fn struct_field_moved_owner<'a>(parsed: &ParsedFile, field: Node<'_>, owners: &[&'a str]) -> Option<&'a str> {
    match field.kind() {
        "shorthand_field_initializer" => owners.iter().copied().find(|owner| *owner == parsed.node_text(field)),
        "field_initializer" => field
            .child_by_field_name("value")
            .and_then(|value| container_moved_owner(parsed, value, owners)),
        _ => None,
    }
}
