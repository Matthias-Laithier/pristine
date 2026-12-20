use tree_sitter::Node;

use crate::syntax::{ParsedFile, named_children, named_subtree};

enum BindingStep {
    Found(String),
    Continue,
    Ambiguous,
}

fn receiver<'a>(call: Node<'a>) -> Option<Node<'a>> {
    let function = call.child_by_field_name("function")?;
    (function.kind() == "field_expression")
        .then(|| function.child_by_field_name("value"))
        .flatten()
}

pub(super) fn root_receiver<'a>(mut node: Node<'a>) -> Node<'a> {
    while node.kind() == "call_expression" {
        let Some(value) = receiver(node) else {
            return node;
        };
        node = value;
    }
    node
}

fn let_pattern_name<'a>(parsed: &'a ParsedFile, decl: Node<'_>) -> Option<&'a str> {
    let pattern = decl.child_by_field_name("pattern")?;
    if pattern.kind() == "identifier" {
        return Some(parsed.node_text(pattern));
    }
    named_children(pattern)
        .into_iter()
        .find(|child| child.kind() == "identifier")
        .map(|ident| parsed.node_text(ident))
}

fn is_extension_of(parsed: &ParsedFile, expr: Node<'_>, var: &str) -> bool {
    let root = root_receiver(expr);
    root.kind() == "identifier" && parsed.node_text(root) == var
}

fn is_fresh_router_expr(expr: Node<'_>) -> bool {
    expr.kind() == "call_expression" && root_receiver(expr).kind() != "identifier"
}

fn has_non_extending_assign(parsed: &ParsedFile, node: Node<'_>, var: &str) -> bool {
    named_subtree(node).into_iter().any(|child| {
        if child.kind() != "assignment_expression" {
            return false;
        }
        let Some(left) = child.child_by_field_name("left").filter(|n| n.kind() == "identifier") else {
            return false;
        };
        if parsed.node_text(left) != var {
            return false;
        }
        !child
            .child_by_field_name("right")
            .is_some_and(|right| is_extension_of(parsed, right, var))
    })
}

fn inspect_let(parsed: &ParsedFile, stmt: Node<'_>, var: &str) -> BindingStep {
    if let_pattern_name(parsed, stmt) != Some(var) {
        return BindingStep::Continue;
    }
    let Some(value) = stmt.child_by_field_name("value") else {
        return BindingStep::Ambiguous;
    };
    if is_extension_of(parsed, value, var) {
        return BindingStep::Continue;
    }
    if is_fresh_router_expr(value) {
        return BindingStep::Found(format!("decl:{}", stmt.start_byte()));
    }
    BindingStep::Ambiguous
}

fn inspect_statement(parsed: &ParsedFile, stmt: Node<'_>, var: &str) -> BindingStep {
    if stmt.kind() == "let_declaration" {
        return inspect_let(parsed, stmt, var);
    }
    let expr = if stmt.kind() == "expression_statement" {
        named_children(stmt).into_iter().next()
    } else {
        Some(stmt)
    };
    if let Some(assign) = expr.filter(|node| node.kind() == "assignment_expression")
        && let Some(left) = assign.child_by_field_name("left").filter(|n| n.kind() == "identifier")
        && parsed.node_text(left) == var
    {
        let Some(right) = assign.child_by_field_name("right") else {
            return BindingStep::Ambiguous;
        };
        if is_extension_of(parsed, right, var) {
            return BindingStep::Continue;
        }
        return if is_fresh_router_expr(right) {
            BindingStep::Found(format!("assign:{}", stmt.start_byte()))
        } else {
            BindingStep::Ambiguous
        };
    }
    if has_non_extending_assign(parsed, stmt, var) {
        return BindingStep::Ambiguous;
    }
    BindingStep::Continue
}

fn param_matches(parsed: &ParsedFile, param: Node<'_>, var: &str) -> bool {
    let pattern = param.child_by_field_name("pattern").unwrap_or(param);
    if pattern.kind() == "identifier" {
        return parsed.node_text(pattern) == var;
    }
    named_children(pattern)
        .into_iter()
        .find(|child| child.kind() == "identifier")
        .is_some_and(|node| parsed.node_text(node) == var)
}

fn scope_has_param(parsed: &ParsedFile, scope: Node<'_>, var: &str) -> bool {
    scope.child_by_field_name("parameters").is_some_and(|params| {
        named_children(params)
            .into_iter()
            .any(|p| param_matches(parsed, p, var))
    })
}

pub(super) fn fresh_binding_key(expr: Node<'_>) -> Option<String> {
    let parent = expr.parent()?;
    if parent.kind() == "let_declaration" && parent.child_by_field_name("value").map(|v| v.id()) == Some(expr.id()) {
        return Some(format!("decl:{}", parent.start_byte()));
    }
    if parent.kind() == "assignment_expression"
        && parent.child_by_field_name("right").map(|v| v.id()) == Some(expr.id())
        && parent
            .child_by_field_name("left")
            .is_some_and(|n| n.kind() == "identifier")
    {
        let stmt = parent
            .parent()
            .filter(|n| n.kind() == "expression_statement")
            .unwrap_or(parent);
        return Some(format!("assign:{}", stmt.start_byte()));
    }
    None
}

fn scan_block_before(parsed: &ParsedFile, anchor: Node<'_>, var: &str) -> BindingStep {
    let mut prev = anchor.prev_named_sibling();
    while let Some(stmt) = prev {
        match inspect_statement(parsed, stmt, var) {
            BindingStep::Continue => prev = stmt.prev_named_sibling(),
            step => return step,
        }
    }
    BindingStep::Continue
}

fn step_parent(parsed: &ParsedFile, parent: Node<'_>, child: Node<'_>, var: &str) -> BindingStep {
    if parent.kind() == "block" {
        return scan_block_before(parsed, child, var);
    }
    if matches!(parent.kind(), "function_item" | "closure_expression") {
        return match scope_has_param(parsed, parent, var) {
            true => BindingStep::Found(format!("param:{}:{var}", parent.start_byte())),
            false => BindingStep::Ambiguous,
        };
    }
    BindingStep::Continue
}

pub(super) fn resolve_var_origin(parsed: &ParsedFile, anchor: Node<'_>, var: &str) -> Option<String> {
    let mut current = anchor;
    while let Some(parent) = current.parent() {
        match step_parent(parsed, parent, current, var) {
            BindingStep::Found(key) => return Some(key),
            BindingStep::Ambiguous => return None,
            BindingStep::Continue => current = parent,
        }
    }
    None
}
