use tree_sitter::Node;

use crate::syntax::ParsedFile;

pub(super) fn pattern_binds(parsed: &ParsedFile, pattern: Node<'_>, name: &str) -> bool {
    match pattern.kind() {
        "identifier" | "shorthand_field_identifier" => parsed.node_text(pattern).trim_start_matches("r#") == name,
        "field_pattern" => pattern
            .child_by_field_name("pattern")
            .or_else(|| pattern.child_by_field_name("name"))
            .is_some_and(|inner| pattern_binds(parsed, inner, name)),
        "match_pattern" => {
            let condition_id = pattern.child_by_field_name("condition").map(|node| node.id());
            let mut cursor = pattern.walk();
            pattern
                .named_children(&mut cursor)
                .any(|child| Some(child.id()) != condition_id && pattern_binds(parsed, child, name))
        }
        "struct_pattern" | "tuple_struct_pattern" => {
            let path_id = pattern.child_by_field_name("type").map(|node| node.id());
            let mut cursor = pattern.walk();
            pattern
                .named_children(&mut cursor)
                .any(|child| Some(child.id()) != path_id && pattern_binds(parsed, child, name))
        }
        "scoped_identifier" | "type_identifier" | "scoped_type_identifier" => false,
        _ => {
            let mut cursor = pattern.walk();
            pattern
                .named_children(&mut cursor)
                .any(|child| pattern_binds(parsed, child, name))
        }
    }
}

fn parameter_binds(parsed: &ParsedFile, param: Node<'_>, name: &str) -> bool {
    match param.kind() {
        "parameter" => param
            .child_by_field_name("pattern")
            .is_some_and(|pattern| pattern_binds(parsed, pattern, name)),
        "self_parameter" => name == "self",
        _ => pattern_binds(parsed, param, name),
    }
}

pub(super) fn node_within(container: Node<'_>, target: Node<'_>) -> bool {
    container.start_byte() <= target.start_byte() && target.end_byte() <= container.end_byte()
}

fn condition_let_binds(parsed: &ParsedFile, condition: Node<'_>, target: Node<'_>, name: &str) -> bool {
    if condition.kind() == "let_condition" {
        return condition.end_byte() <= target.start_byte()
            && condition
                .child_by_field_name("pattern")
                .is_some_and(|pattern| pattern_binds(parsed, pattern, name));
    }
    if condition.kind() != "let_chain" {
        return false;
    }
    let mut cursor = condition.walk();
    condition
        .named_children(&mut cursor)
        .any(|child| condition_let_binds(parsed, child, target, name))
}

pub(super) fn let_condition_binds(parsed: &ParsedFile, node: Node<'_>, target: Node<'_>, name: &str) -> bool {
    let Some(condition) = node.child_by_field_name("condition") else {
        return false;
    };
    let in_body = node
        .child_by_field_name("consequence")
        .or_else(|| node.child_by_field_name("body"))
        .is_some_and(|body| node_within(body, target));
    (in_body || node_within(condition, target)) && condition_let_binds(parsed, condition, target, name)
}

pub(super) fn match_arm_binds(parsed: &ParsedFile, arm: Node<'_>, target: Node<'_>, name: &str) -> bool {
    let Some(pattern) = arm.child_by_field_name("pattern") else {
        return false;
    };
    let in_value = arm
        .child_by_field_name("value")
        .is_some_and(|value| node_within(value, target));
    let in_guard = pattern
        .child_by_field_name("condition")
        .is_some_and(|guard| node_within(guard, target));
    (in_value || in_guard) && pattern_binds(parsed, pattern, name)
}

pub(super) fn scoped_arm_binds(
    parsed: &ParsedFile,
    ancestor: Node<'_>,
    target: Node<'_>,
    body_field: &str,
    name: &str,
) -> bool {
    ancestor
        .child_by_field_name(body_field)
        .is_some_and(|body| node_within(body, target))
        && ancestor
            .child_by_field_name("pattern")
            .is_some_and(|pattern| pattern_binds(parsed, pattern, name))
}

pub(super) fn parameters_bind(parsed: &ParsedFile, params: Node<'_>, name: &str) -> bool {
    let mut cursor = params.walk();
    params
        .named_children(&mut cursor)
        .any(|param| parameter_binds(parsed, param, name))
}
