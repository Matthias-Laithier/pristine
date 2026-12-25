use tree_sitter::Node;

use crate::checks::core::placement::cohesion::shared::Set;
use crate::syntax::python_calls::qualified_callee;

use super::bindings::{LanguageSpec, ModuleState, is_function_valued, value_of, value_of_in};
use crate::syntax::Language;

const IMPORT_CALL_PREFIXES: &[&str] = &["require(", "import(", "await import("];
const IMPORT_PREFIX_LEN: usize = 13;
const TYPING_MODULES: &[&str] = &["typing.", "typing_extensions.", "collections.abc."];
const BUILTIN_TYPES: &[&str] = &[
    "dict",
    "list",
    "set",
    "frozenset",
    "tuple",
    "type",
    "str",
    "int",
    "float",
    "bool",
    "bytes",
];
const TYPE_CONSTRUCTOR_NAMES: &[&str] = &[
    "TypeVar",
    "ParamSpec",
    "TypeVarTuple",
    "NewType",
    "TypedDict",
    "NamedTuple",
];

fn is_type_reference(node: Option<Node<'_>>, state: &ModuleState<'_>) -> bool {
    let Some(node) = node else {
        return false;
    };
    if !matches!(node.kind(), "identifier" | "attribute") {
        return false;
    }
    let text = state.parsed.node_text(node);
    if BUILTIN_TYPES.contains(&text) {
        return true;
    }
    state
        .imports
        .and_then(|imports| qualified_callee(text, imports))
        .is_some_and(|qualified| TYPING_MODULES.iter().any(|module| qualified.starts_with(module)))
}

fn union_members<'tree>(node: Node<'tree>, parsed: &crate::syntax::ParsedFile) -> Vec<Node<'tree>> {
    if node.kind() != "binary_operator"
        || node
            .child_by_field_name("operator")
            .map(|operator| parsed.node_text(operator))
            != Some("|")
    {
        return vec![node];
    }
    let mut members = Vec::new();
    for side in ["left", "right"] {
        if let Some(child) = node.child_by_field_name(side) {
            members.extend(union_members(child, parsed));
        }
    }
    members
}

fn is_type_constructor(name: &str) -> bool {
    if name == "pydantic.create_model" {
        return true;
    }
    ["typing.", "typing_extensions."].iter().any(|module| {
        name.strip_prefix(module)
            .is_some_and(|tail| TYPE_CONSTRUCTOR_NAMES.contains(&tail))
    })
}

fn is_type_call(node: Node<'_>, state: &ModuleState<'_>) -> bool {
    let Some(imports) = state.imports else {
        return false;
    };
    node.child_by_field_name("function")
        .map(|function| state.parsed.node_text(function))
        .is_some_and(|function| {
            qualified_callee(function, imports).is_some_and(|qualified| is_type_constructor(&qualified))
        })
}

fn is_union_type(node: Node<'_>, state: &ModuleState<'_>) -> bool {
    let members = union_members(node, state.parsed);
    members.len() > 1
        && members
            .iter()
            .any(|member| member.kind() == "none" || is_type_expression(Some(*member), state))
}

fn is_type_expression(node: Option<Node<'_>>, state: &ModuleState<'_>) -> bool {
    let Some(node) = node else {
        return false;
    };
    match node.kind() {
        "subscript" => is_type_reference(node.child_by_field_name("value"), state),
        "call" => is_type_call(node, state),
        "binary_operator" => is_union_type(node, state),
        _ => is_type_reference(Some(node), state),
    }
}

fn is_special_name(name: &str) -> bool {
    name == "_"
        || name
            .strip_prefix("__")
            .is_some_and(|rest| rest.chars().all(|ch| ch.is_alphanumeric() || ch == '_'))
}

fn item_has_trailing_binding(item: Node<'_>, spec: LanguageSpec, lang: Language, started: &mut bool) -> bool {
    let kind = item.kind();
    if spec.binding_kinds().contains(&kind) {
        return step_binding(item, lang, started);
    }
    if !spec.binding_containers().contains(&kind) {
        return false;
    }
    let mut cursor = item.walk();
    item.named_children(&mut cursor)
        .filter(|child| spec.binding_kinds().contains(&child.kind()))
        .any(|child| step_binding(child, lang, started))
}

fn step_binding(child: Node<'_>, lang: Language, started: &mut bool) -> bool {
    let is_fn = is_function_valued(value_of_in(child, lang));
    if *started && !is_fn {
        return true;
    }
    *started |= is_fn;
    false
}

pub(super) fn has_trailing_binding(statements: &[Node<'_>], spec: LanguageSpec, lang: Language) -> bool {
    let mut started = false;
    for &item in statements {
        started |= spec.start_kinds().contains(&item.kind());
        if item_has_trailing_binding(item, spec, lang, &mut started) {
            return true;
        }
    }
    false
}

pub(super) fn is_exempt(binding: Node<'_>, names: &Set, state: &ModuleState<'_>) -> bool {
    if names.iter().all(|name| is_special_name(name)) {
        return true;
    }
    let parsed = state.parsed;
    let type_node = binding.child_by_field_name("type");
    if type_node.is_some_and(|node| parsed.node_text(node).ends_with("TypeAlias")) {
        return true;
    }
    let value = value_of(binding);
    let prefix = match value {
        None => "",
        Some(value) if parsed.is_ascii() => {
            let end = (value.start_byte() + IMPORT_PREFIX_LEN).min(parsed.text.len());
            parsed.text.get(value.start_byte()..end).unwrap_or("")
        }
        Some(value) => parsed.node_text(value),
    };
    if IMPORT_CALL_PREFIXES
        .iter()
        .any(|candidate| prefix.starts_with(candidate))
    {
        return true;
    }
    type_node.is_none() && is_type_expression(value, state)
}
