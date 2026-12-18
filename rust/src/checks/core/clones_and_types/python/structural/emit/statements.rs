use tree_sitter::Node;

use super::super::super::super::python_dump::{for_each_child, for_each_named_child, text_of};
use super::super::emitter::{MAX_DEPTH, PyEmitter};

const PATTERN_GROUP_KINDS: &[&str] = &[
    "case_pattern",
    "class_pattern",
    "union_pattern",
    "list_pattern",
    "tuple_pattern",
    "splat_pattern",
    "complex_pattern",
];
const BINDING_GROUP_KINDS: &[&str] = &[
    "pattern_list",
    "tuple_pattern",
    "list_pattern",
    "tuple",
    "list",
    "list_splat_pattern",
    "splat_pattern",
];
const VALUE_PATTERN_KINDS: &[&str] = &[
    "dotted_name",
    "attribute",
    "string",
    "integer",
    "float",
    "true",
    "false",
    "none",
];

pub fn emit_scope_statement(emitter: &mut PyEmitter<'_>, node: Node<'_>) -> bool {
    let kind = node.kind();
    emitter.out.pieces(&["(", kind]);
    for_each_child(node, |child, _| {
        if child.is_named() {
            emitter.out.pieces(&["name:", text_of(emitter.text, child)]);
        }
    });
    emitter.out.push(")");
    true
}

pub fn emit_attribute(emitter: &mut PyEmitter<'_>, node: Node<'_>, scope: Option<usize>, depth: usize) -> bool {
    let (Some(object), Some(attribute)) = (
        node.child_by_field_name("object"),
        node.child_by_field_name("attribute"),
    ) else {
        return false;
    };
    emitter.out.push("(attribute");
    emitter.emit(object, scope, depth + 1);
    emitter.out.pieces(&["attr:", text_of(emitter.text, attribute)]);
    emitter.out.push(")");
    true
}

pub fn emit_keyword_argument(emitter: &mut PyEmitter<'_>, node: Node<'_>, scope: Option<usize>, depth: usize) -> bool {
    let (Some(name), Some(value)) = (node.child_by_field_name("name"), node.child_by_field_name("value")) else {
        return false;
    };
    emitter.out.push("(keyword_argument");
    emitter.out.pieces(&["name:", text_of(emitter.text, name)]);
    emitter.emit(value, scope, depth + 1);
    emitter.out.push(")");
    true
}

pub fn emit_binding(emitter: &mut PyEmitter<'_>, node: Node<'_>, scope: Option<usize>, depth: usize) {
    if depth > MAX_DEPTH {
        emitter.out.push("...");
        return;
    }
    match node.kind() {
        "identifier" => emitter.bound(scope, text_of(emitter.text, node)),
        "as_pattern_target" => {
            if node.named_child_count() > 0
                && let Some(inner) = node.named_child(0)
            {
                emit_binding(emitter, inner, scope, depth + 1);
            }
        }
        kind if BINDING_GROUP_KINDS.contains(&kind) => {
            emitter.out.pieces(&["(", kind]);
            for_each_named_child(node, |child| emit_binding(emitter, child, scope, depth + 1));
            emitter.out.push(")");
        }
        _ => emitter.emit(node, scope, depth + 1),
    }
}

pub fn emit_assignment(emitter: &mut PyEmitter<'_>, node: Node<'_>, scope: Option<usize>, depth: usize) {
    emitter.out.push("(assignment");
    if let Some(left) = node.child_by_field_name("left") {
        emit_binding(emitter, left, scope, depth + 1);
    }
    emitter.emit_fields(node, &["type", "right"], scope, depth);
    emitter.out.push(")");
}

pub fn emit_augmented_assignment(emitter: &mut PyEmitter<'_>, node: Node<'_>, scope: Option<usize>, depth: usize) {
    emitter.out.push("(augmented_assignment");
    if let Some(left) = node.child_by_field_name("left") {
        emit_binding(emitter, left, scope, depth + 1);
    }
    if let Some(operator) = node.child_by_field_name("operator") {
        emitter.out.pieces(&["op:", text_of(emitter.text, operator)]);
    }
    emitter.emit_fields(node, &["right"], scope, depth);
    emitter.out.push(")");
}

pub fn emit_as_pattern(emitter: &mut PyEmitter<'_>, node: Node<'_>, scope: Option<usize>, depth: usize) {
    emitter.out.push("(as_pattern");
    let alias = node.child_by_field_name("alias");
    for_each_named_child(node, |child| {
        if Some(child) == alias {
            emit_binding(emitter, child, scope, depth + 1);
        } else if child.kind() == "case_pattern" {
            emit_pattern(emitter, child, scope, depth + 1);
        } else {
            emitter.emit(child, scope, depth + 1);
        }
    });
    emitter.out.push(")");
}

pub fn emit_case_clause(emitter: &mut PyEmitter<'_>, node: Node<'_>, scope: Option<usize>, depth: usize) {
    emitter.out.push("(case_clause");
    for_each_named_child(node, |child| {
        if child.kind() == "case_pattern" {
            emit_pattern(emitter, child, scope, depth + 1);
        } else {
            emitter.emit(child, scope, depth + 1);
        }
    });
    emitter.out.push(")");
}

pub fn emit_pattern(emitter: &mut PyEmitter<'_>, node: Node<'_>, scope: Option<usize>, depth: usize) {
    if depth > MAX_DEPTH {
        emitter.out.push("...");
        return;
    }
    let kind = node.kind();
    match kind {
        "identifier" => emitter.bound(scope, text_of(emitter.text, node)),
        "keyword_pattern" => emit_keyword_pattern(emitter, node, scope, depth),
        "dict_pattern" => emit_dict_pattern(emitter, node, scope, depth),
        kind if VALUE_PATTERN_KINDS.contains(&kind) => emitter.emit(node, scope, depth + 1),
        kind if PATTERN_GROUP_KINDS.contains(&kind) => {
            emitter.out.pieces(&["(", kind]);
            for_each_named_child(node, |child| emit_pattern(emitter, child, scope, depth + 1));
            emitter.out.push(")");
        }
        _ => emitter.emit(node, scope, depth + 1),
    }
}

fn emit_keyword_pattern(emitter: &mut PyEmitter<'_>, node: Node<'_>, scope: Option<usize>, depth: usize) {
    emitter.out.push("(keyword_pattern");
    let name = node.child_by_field_name("name");
    for_each_named_child(node, |child| {
        if Some(child) == name {
            emitter.out.pieces(&["name:", text_of(emitter.text, child)]);
        } else {
            emit_pattern(emitter, child, scope, depth + 1);
        }
    });
    emitter.out.push(")");
}

fn emit_dict_pattern(emitter: &mut PyEmitter<'_>, node: Node<'_>, scope: Option<usize>, depth: usize) {
    emitter.out.push("(dict_pattern");
    for_each_child(node, |child, field| {
        if !child.is_named() {
            return;
        }
        if field == Some("key") {
            emitter.emit(child, scope, depth + 1);
        } else {
            emit_pattern(emitter, child, scope, depth + 1);
        }
    });
    emitter.out.push(")");
}
