use tree_sitter::Node;

use super::patterns::MAIN_GUARD;
use crate::syntax::fields::{FieldIds, child_by_field_id, field_ids};
use crate::syntax::{Language, ParsedFile, children_by_field, kind_name, named_children};

const PYTHON_STOP_TEXT: &str = "import_statement import_from_statement typed_parameter comment";
const SCRIPT_STOP_TEXT: &str = "function_definition function_declaration generator_function_declaration lambda arrow_function function_expression decorator generator_function import_statement comment interface_declaration type_alias_declaration";

fn is_js_field(kind: &str) -> bool {
    matches!(kind, "public_field_definition" | "field_definition")
}

fn allows_script(lang: Language, fields: &FieldIds, parent: Node<'_>, child: Node<'_>) -> bool {
    let kind = kind_name(lang, parent.kind_id());
    let child_kind = kind_name(lang, child.kind_id());
    if matches!(kind, "class_declaration" | "abstract_class_declaration" | "class") {
        return matches!(child_kind, "class_heritage" | "class_body" | "decorator");
    }
    let allowed = (!is_js_field(kind) && kind != "method_definition") || child_kind == "decorator";
    allowed
        || (child_kind == "computed_property_name" && child_by_field_id(parent, fields.name) == Some(child))
        || (is_js_field(kind)
            && child_by_field_id(parent, fields.value) == Some(child)
            && has_static_modifier(lang, parent))
}

fn has_static_modifier(lang: Language, parent: Node<'_>) -> bool {
    let mut cursor = parent.walk();
    parent
        .children(&mut cursor)
        .any(|child| kind_name(lang, child.kind_id()) == "static")
}

fn python_default_allowed(fields: &FieldIds, parent: Node<'_>, node: Node<'_>) -> bool {
    let Some(parameters) = child_by_field_id(parent, fields.parameters) else {
        return false;
    };
    named_children(parameters)
        .into_iter()
        .filter(|child| kind_name(Language::Python, child.kind_id()).contains("default_"))
        .filter_map(|child| child_by_field_id(child, fields.value))
        .any(|value| value.start_byte() <= node.start_byte() && node.end_byte() <= value.end_byte())
}

fn generator_allowed(fields: &FieldIds, parent: Node<'_>, node: Node<'_>) -> bool {
    let iterable = named_children(parent)
        .into_iter()
        .find(|child| kind_name(Language::Python, child.kind_id()) == "for_in_clause")
        .and_then(|clause| child_by_field_id(clause, fields.right));
    iterable
        .is_some_and(|iterable| iterable.start_byte() <= node.start_byte() && node.end_byte() <= iterable.end_byte())
}

fn allows_python(fields: &FieldIds, parent: Node<'_>, child: Node<'_>, node: Node<'_>) -> bool {
    let kind = kind_name(Language::Python, parent.kind_id());
    if kind == "assignment" {
        return child_by_field_id(parent, fields.left) == Some(child)
            || child_by_field_id(parent, fields.right) == Some(child);
    }
    if kind == "class_definition" {
        return parent.child_by_field_name("superclasses") == Some(child)
            || child_by_field_id(parent, fields.body) == Some(child);
    }
    if matches!(kind, "function_definition" | "lambda") {
        return python_default_allowed(fields, parent, node);
    }
    kind != "generator_expression" || generator_allowed(fields, parent, node)
}

fn main_guard_blocks(parsed: &ParsedFile, current: Node<'_>, child: Node<'_>, guard: bool) -> bool {
    let fields = field_ids(parsed.language);
    let condition = (guard && parsed.kind_of(current) == "if_statement")
        .then(|| child_by_field_id(current, fields.condition))
        .flatten();
    let main = condition.is_some_and(|condition| {
        MAIN_GUARD
            .as_ref()
            .is_some_and(|regex| regex.is_match(&parsed.compact_text(Some(condition))))
    });
    main && !children_by_field(current, "alternative").contains(&child)
}

fn blocks(parsed: &ParsedFile, current: Node<'_>, child: Node<'_>, node: Node<'_>, python: bool, guard: bool) -> bool {
    let lang = parsed.language;
    let fields = field_ids(lang);
    let kind = kind_name(lang, current.kind_id());
    let stops = if python { PYTHON_STOP_TEXT } else { SCRIPT_STOP_TEXT };
    stops.split_whitespace().any(|stop| stop == kind)
        || main_guard_blocks(parsed, current, child, guard)
        || (python && !allows_python(fields, current, child, node))
        || (!python && !allows_script(lang, fields, current, child))
}

pub(super) fn is_eager(parsed: &ParsedFile, node: Node<'_>, python: bool, guard: bool) -> bool {
    let mut child = node;
    let mut parent = node.parent();
    while let Some(current) = parent {
        if blocks(parsed, current, child, node, python, guard) {
            return false;
        }
        child = current;
        parent = current.parent();
    }
    true
}

fn push_python_defaults<'a>(fields: &FieldIds, node: Node<'a>, stack: &mut Vec<Node<'a>>) {
    let Some(params) = child_by_field_id(node, fields.parameters) else {
        return;
    };
    stack.extend(
        named_children(params)
            .into_iter()
            .filter(|child| kind_name(Language::Python, child.kind_id()).contains("default_"))
            .filter_map(|child| child_by_field_id(child, fields.value)),
    );
}

fn push_python_generator_iterable<'a>(fields: &FieldIds, node: Node<'a>, stack: &mut Vec<Node<'a>>) {
    let iterable = named_children(node)
        .into_iter()
        .find(|child| kind_name(Language::Python, child.kind_id()) == "for_in_clause")
        .and_then(|clause| child_by_field_id(clause, fields.right));
    stack.extend(iterable);
}

fn push_python_children<'a>(fields: &FieldIds, node: Node<'a>, stack: &mut Vec<Node<'a>>) {
    let kind = kind_name(Language::Python, node.kind_id());
    if PYTHON_STOP_TEXT.split_whitespace().any(|stop| stop == kind) {
        return;
    }
    if matches!(kind, "function_definition" | "lambda") {
        push_python_defaults(fields, node, stack);
        return;
    }
    if kind == "generator_expression" {
        push_python_generator_iterable(fields, node, stack);
        return;
    }
    stack.extend(
        named_children(node)
            .into_iter()
            .filter(|child| allows_python(fields, node, *child, *child)),
    );
}

fn push_script_children<'a>(lang: Language, fields: &FieldIds, node: Node<'a>, stack: &mut Vec<Node<'a>>) {
    let kind = kind_name(lang, node.kind_id());
    if SCRIPT_STOP_TEXT.split_whitespace().any(|stop| stop == kind) {
        return;
    }
    stack.extend(
        named_children(node)
            .into_iter()
            .filter(|child| allows_script(lang, fields, node, *child)),
    );
}

fn is_main_guard_if(parsed: &ParsedFile, fields: &FieldIds, node: Node<'_>, guard: bool) -> bool {
    guard
        && parsed.kind_of(node) == "if_statement"
        && child_by_field_id(node, fields.condition).is_some_and(|c| {
            MAIN_GUARD
                .as_ref()
                .is_some_and(|r| r.is_match(&parsed.compact_text(Some(c))))
        })
}

pub(super) fn eager_nodes<'a>(parsed: &'a ParsedFile, kinds: &[&str], python: bool, guard: bool) -> Vec<Node<'a>> {
    let lang = parsed.language;
    let fields = field_ids(lang);
    let mut found = Vec::new();
    let mut stack = vec![parsed.root()];
    while let Some(node) = stack.pop() {
        if kinds.contains(&kind_name(lang, node.kind_id())) {
            found.push(node);
        }
        if is_main_guard_if(parsed, fields, node, guard) {
            stack.extend(children_by_field(node, "alternative"));
        } else if python {
            push_python_children(fields, node, &mut stack);
        } else {
            push_script_children(lang, fields, node, &mut stack);
        }
    }
    found
}
