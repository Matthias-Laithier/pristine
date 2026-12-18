use rustc_hash::FxHashSet;
use tree_sitter::Node;

use super::super::super::super::python_dump::{
    body_block, decorator_expressions, default_expressions, for_each_named_child, has_token, parameter_names,
    signature_header, text_of,
};
use super::super::emitter::PyEmitter;
use super::super::names::collect_target_names;
use super::super::qualify::collect_statements;
use super::statements::emit_binding;

struct Clause<'a> {
    node: Node<'a>,
    conditions: Vec<Node<'a>>,
}

pub fn emit_function(
    emitter: &mut PyEmitter<'_>,
    function: Node<'_>,
    wrapper: Option<Node<'_>>,
    outer: Option<usize>,
    depth: usize,
) {
    emit_function_header(emitter, function, wrapper, outer, depth);
    let mut statements = Vec::new();
    collect_statements(emitter.text, function, &mut statements, emitter.symbols);
    let child = emitter.function_scope(function, &statements, outer);
    for statement in &statements {
        emitter.emit(*statement, Some(child), depth + 1);
    }
    emitter.out.push(")");
}

fn emit_function_header(
    emitter: &mut PyEmitter<'_>,
    function: Node<'_>,
    wrapper: Option<Node<'_>>,
    outer: Option<usize>,
    depth: usize,
) {
    emitter
        .out
        .pieces(&["(function_definition:", &signature_header(function)]);
    if let Some(name) = function.child_by_field_name("name") {
        emitter.bound(outer, text_of(emitter.text, name));
    }
    if let Some(wrapper) = wrapper {
        for decorator in decorator_expressions(wrapper) {
            emitter.emit(decorator, outer, depth + 1);
        }
    }
    if let Some(parameters) = function.child_by_field_name("parameters") {
        for default in default_expressions(parameters) {
            emitter.emit(default, outer, depth + 1);
        }
    }
    emitter.emit_fields(function, &["return_type"], outer, depth);
}

pub fn emit_lambda(emitter: &mut PyEmitter<'_>, node: Node<'_>, outer: Option<usize>, depth: usize) {
    emitter.out.push("(lambda");
    if let Some(parameters) = node.child_by_field_name("parameters") {
        for default in default_expressions(parameters) {
            emitter.emit(default, outer, depth + 1);
        }
    }
    let parameters = parameter_names(emitter.text, node);
    let child = emitter.push_scope(&parameters, FxHashSet::default(), FxHashSet::default(), outer);
    if let Some(body) = node.child_by_field_name("body") {
        emitter.emit(body, Some(child), depth + 1);
    }
    emitter.out.push(")");
}

pub fn emit_class(
    emitter: &mut PyEmitter<'_>,
    class: Node<'_>,
    wrapper: Option<Node<'_>>,
    outer: Option<usize>,
    depth: usize,
) {
    emitter.out.push("(class_definition");
    if let Some(name) = class.child_by_field_name("name") {
        emitter.bound(outer, text_of(emitter.text, name));
    }
    if let Some(wrapper) = wrapper {
        for decorator in decorator_expressions(wrapper) {
            emitter.emit(decorator, outer, depth + 1);
        }
    }
    emitter.emit_fields(class, &["superclasses"], outer, depth);
    if let Some(block) = body_block(class) {
        emit_class_body(emitter, block, depth);
    }
    emitter.out.push(")");
}

fn emit_class_body(emitter: &mut PyEmitter<'_>, block: Node<'_>, depth: usize) {
    let comment = emitter.symbols.comment;
    for_each_named_child(block, |statement| {
        if statement.kind_id() != comment {
            emitter.emit(statement, None, depth + 1);
        }
    });
}

pub fn emit_comprehension(emitter: &mut PyEmitter<'_>, node: Node<'_>, outer: Option<usize>, depth: usize) {
    let element = node.child_by_field_name("body");
    let clauses = collect_clauses(node);
    emitter.out.pieces(&["(", node.kind()]);
    if let Some(first) = clauses.first()
        && let Some(iterable) = first.node.child_by_field_name("right")
    {
        emitter.emit(iterable, outer, depth + 1);
    }
    let child = comprehension_scope(emitter, &clauses, outer);
    emit_clauses(emitter, &clauses, child, depth);
    if let Some(element) = element {
        emitter.emit(element, Some(child), depth + 1);
    }
    emitter.out.push(")");
}

fn collect_clauses<'a>(node: Node<'a>) -> Vec<Clause<'a>> {
    let mut clauses: Vec<Clause<'a>> = Vec::new();
    for_each_named_child(node, |child| match child.kind() {
        "for_in_clause" => clauses.push(Clause {
            node: child,
            conditions: Vec::new(),
        }),
        "if_clause" => push_condition(child, &mut clauses),
        _ => {}
    });
    clauses
}

fn push_condition<'a>(child: Node<'a>, clauses: &mut [Clause<'a>]) {
    let Some(clause) = clauses.last_mut() else {
        return;
    };
    if child.named_child_count() > 0
        && let Some(condition) = child.named_child(0)
    {
        clause.conditions.push(condition);
    }
}

fn comprehension_scope(emitter: &mut PyEmitter<'_>, clauses: &[Clause<'_>], outer: Option<usize>) -> usize {
    let mut targets: FxHashSet<&str> = FxHashSet::default();
    for clause in clauses {
        if let Some(left) = clause.node.child_by_field_name("left") {
            collect_target_names(emitter.text, left, &mut targets);
        }
    }
    emitter.push_scope(&[], targets, FxHashSet::default(), outer)
}

fn emit_clauses(emitter: &mut PyEmitter<'_>, clauses: &[Clause<'_>], child: usize, depth: usize) {
    for (index, clause) in clauses.iter().enumerate() {
        let asynchronous = if has_token(clause.node, "async") {
            "true"
        } else {
            "false"
        };
        emitter.out.pieces(&["(G:", asynchronous, ")"]);
        if let Some(left) = clause.node.child_by_field_name("left") {
            emit_binding(emitter, left, Some(child), depth + 1);
        }
        if index > 0
            && let Some(iterable) = clause.node.child_by_field_name("right")
        {
            emitter.emit(iterable, Some(child), depth + 1);
        }
        for condition in &clause.conditions {
            emitter.emit(*condition, Some(child), depth + 1);
        }
        emitter.out.push(")");
    }
}
