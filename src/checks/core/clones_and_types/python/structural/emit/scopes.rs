use rustc_hash::FxHashSet;
use tree_sitter::Node;

use super::super::super::super::python_dump::{
    body_block, decorator_expressions, default_expressions, for_each_named_child, parameter_names, signature_header,
    text_of,
};
use super::super::emitter::PyEmitter;
use super::super::names::collect_target_names;
use super::super::qualify::collect_statements;
use super::super::shapes::{FLAG_IF_CLAUSE, PyTag, has_unnamed_token};
use super::statements::emit_binding_node;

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
    if let Some(name) = emitter.table.child(function, emitter.table.fields.name) {
        emitter.bound(outer, text_of(emitter.text, name));
    }
    if let Some(wrapper) = wrapper {
        for decorator in decorator_expressions(wrapper) {
            emitter.emit(decorator, outer, depth + 1);
        }
    }
    if let Some(parameters) = emitter.table.child(function, emitter.table.fields.parameters) {
        for default in default_expressions(parameters) {
            emitter.emit(default, outer, depth + 1);
        }
    }
    emitter.emit_field(function, emitter.table.fields.return_type, outer, depth);
}

pub fn emit_lambda(emitter: &mut PyEmitter<'_>, node: Node<'_>, outer: Option<usize>, depth: usize) {
    emitter.out.push("(lambda");
    if let Some(parameters) = emitter.table.child(node, emitter.table.fields.parameters) {
        for default in default_expressions(parameters) {
            emitter.emit(default, outer, depth + 1);
        }
    }
    let parameters = parameter_names(emitter.text, node);
    let child = emitter.push_scope(&parameters, FxHashSet::default(), FxHashSet::default(), outer);
    emitter.emit_field(node, emitter.table.fields.body, Some(child), depth);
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
    if let Some(name) = emitter.table.child(class, emitter.table.fields.name) {
        emitter.bound(outer, text_of(emitter.text, name));
    }
    if let Some(wrapper) = wrapper {
        for decorator in decorator_expressions(wrapper) {
            emitter.emit(decorator, outer, depth + 1);
        }
    }
    emitter.emit_field(class, emitter.table.fields.superclasses, outer, depth);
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
    let fields = &emitter.table.fields;
    let element = emitter.table.child(node, fields.body);
    let clauses = collect_clauses(emitter, node);
    emitter.out.pieces(&["(", emitter.table.kind_name(node.kind_id())]);
    if let Some(first) = clauses.first()
        && let Some(iterable) = emitter.table.child(first.node, fields.right)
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

fn collect_clauses<'a>(emitter: &PyEmitter<'_>, node: Node<'a>) -> Vec<Clause<'a>> {
    let mut clauses: Vec<Clause<'a>> = Vec::new();
    for_each_named_child(node, |child| {
        let kind_id = child.kind_id();
        if emitter.table.tag(kind_id) == PyTag::ForInClause {
            clauses.push(Clause {
                node: child,
                conditions: Vec::new(),
            });
        } else if emitter.table.flags(kind_id) & FLAG_IF_CLAUSE != 0 {
            push_condition(child, &mut clauses);
        }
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
    let left_field = emitter.table.fields.left;
    for clause in clauses {
        if let Some(left) = emitter.table.child(clause.node, left_field) {
            collect_target_names(emitter.text, left, &mut targets);
        }
    }
    emitter.push_scope(&[], targets, FxHashSet::default(), outer)
}

fn emit_clauses(emitter: &mut PyEmitter<'_>, clauses: &[Clause<'_>], child: usize, depth: usize) {
    let fields = &emitter.table.fields;
    let async_token = emitter.table.async_token;
    for (index, clause) in clauses.iter().enumerate() {
        let mut cursor = clause.node.walk();
        let asynchronous = if has_unnamed_token(&mut cursor, async_token) {
            "true"
        } else {
            "false"
        };
        emitter.out.pieces(&["(G:", asynchronous, ")"]);
        if let Some(left) = emitter.table.child(clause.node, fields.left) {
            emit_binding_node(emitter, left, Some(child), depth + 1);
        }
        if index > 0
            && let Some(iterable) = emitter.table.child(clause.node, fields.right)
        {
            emitter.emit(iterable, Some(child), depth + 1);
        }
        for condition in &clause.conditions {
            emitter.emit(*condition, Some(child), depth + 1);
        }
        emitter.out.push(")");
    }
}
