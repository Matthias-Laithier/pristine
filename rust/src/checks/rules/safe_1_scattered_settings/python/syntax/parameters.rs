use super::super::super::rules::PY_ENV_PARAM_NAMES;
use super::super::types::{ENV_INFERRED, ENV_MAPPING_BASES, ENV_NONE, ENV_PROVEN, ParamInfo};
use super::{is_mapping_annotation, strip_optional};
use crate::checks::boundaries::data_flow::common::{py_first_non_comment, py_non_comment_children, unwrap_parens};
use crate::syntax::parsing::module_statements;
use crate::syntax::python_strings::is_constant_string;
use crate::syntax::{ParsedFile, named_children};
use rustc_hash::FxHashMap;
use tree_sitter::Node;

pub(crate) fn splat_name(parsed: &ParsedFile, node: Node<'_>) -> Option<String> {
    matches!(node.kind(), "list_splat_pattern" | "dictionary_splat_pattern").then_some(())?;
    let first = py_first_non_comment(node)?;
    (first.kind() == "identifier").then(|| parsed.node_text(first).to_string())
}
fn kw_annotation(annotation: Option<&str>) -> Option<String> {
    (!annotation.is_some_and(|ann| strip_optional(ann) == "str")).then(|| "object".to_string())
}
fn typed_param_info<'tree>(parsed: &ParsedFile, param: Node<'tree>) -> ParamInfo<'tree> {
    let first = py_first_non_comment(param);
    let annotation = parsed.text_of(param.child_by_field_name("type")).map(str::to_string);
    let Some(first) = first else {
        return (None, None, None);
    };
    match first.kind() {
        "identifier" => (parsed.text_of(Some(first)).map(str::to_string), annotation, None),
        "list_splat_pattern" => (splat_name(parsed, first), Some("tuple".to_string()), None),
        "dictionary_splat_pattern" => (splat_name(parsed, first), kw_annotation(annotation.as_deref()), None),
        _ => (None, None, None),
    }
}
fn param_info<'tree>(parsed: &ParsedFile, param: Node<'tree>) -> ParamInfo<'tree> {
    match param.kind() {
        "identifier" => (parsed.text_of(Some(param)).map(str::to_string), None, None),
        "default_parameter" | "typed_default_parameter" => (
            parsed.text_of(param.child_by_field_name("name")).map(str::to_string),
            parsed.text_of(param.child_by_field_name("type")).map(str::to_string),
            param.child_by_field_name("value"),
        ),
        "typed_parameter" => typed_param_info(parsed, param),
        "list_splat_pattern" => (splat_name(parsed, param), Some("tuple".to_string()), None),
        "dictionary_splat_pattern" => (splat_name(parsed, param), None, None),
        _ => (None, None, None),
    }
}
pub(crate) fn param_infos<'tree>(parsed: &ParsedFile, params: Option<Node<'tree>>) -> Vec<ParamInfo<'tree>> {
    params
        .map(named_children)
        .unwrap_or_default()
        .into_iter()
        .map(|param| param_info(parsed, param))
        .collect()
}
#[derive(Clone, Copy)]
pub(crate) enum ParamScope {
    Function,
    Lambda,
    WsgiHandler,
}

pub(crate) fn param_env_level(name: &str, annotation: Option<&str>, default_is_env: bool, scope: ParamScope) -> i32 {
    if default_is_env {
        return ENV_PROVEN;
    }
    match scope {
        ParamScope::Lambda => return ENV_NONE,
        ParamScope::WsgiHandler if matches!(name, "env" | "environ") => return ENV_NONE,
        ParamScope::WsgiHandler | ParamScope::Function => {}
    }
    if annotation.is_some_and(|ann| is_mapping_annotation(ann, &["_Environ"])) {
        return ENV_PROVEN;
    }
    if PY_ENV_PARAM_NAMES.contains(&name)
        && (annotation.is_none() || annotation.is_some_and(|ann| is_mapping_annotation(ann, ENV_MAPPING_BASES)))
    {
        ENV_INFERRED
    } else {
        ENV_NONE
    }
}

fn string_literal_value(parsed: &ParsedFile, node: Node<'_>) -> Option<String> {
    if !is_constant_string(node) {
        return None;
    }
    if node.kind() == "concatenated_string" {
        let parts: Vec<Option<String>> = py_non_comment_children(node)
            .into_iter()
            .map(|child| string_literal_value(parsed, child))
            .collect();
        if parts.iter().all(Option::is_some) {
            return Some(parts.into_iter().flatten().collect());
        }
        return None;
    }
    Some(
        named_children(node)
            .into_iter()
            .filter(|child| child.kind() == "string_content")
            .map(|child| parsed.node_text(child))
            .collect(),
    )
}
pub(crate) fn module_string_constants(parsed: &ParsedFile) -> FxHashMap<String, Node<'_>> {
    let mut constants: FxHashMap<String, Node<'_>> = FxHashMap::default();
    for statement in module_statements(parsed.root()) {
        if statement.kind() != "assignment" {
            continue;
        }
        let Some(name) = parsed.text_of(statement.child_by_field_name("left")) else {
            continue;
        };
        let Some(value) = statement.child_by_field_name("right") else {
            continue;
        };
        if is_constant_string(value) {
            constants.insert(name.to_string(), value);
        } else {
            constants.remove(name);
        }
    }
    constants
}
pub(crate) fn resolved_constant_key(
    parsed: &ParsedFile,
    key: Option<Node<'_>>,
    constants: &FxHashMap<String, Node<'_>>,
) -> Option<String> {
    let unwrapped = unwrap_parens(key)?;
    let literal = if unwrapped.kind() == "identifier" {
        constants.get(parsed.node_text(unwrapped)).copied()
    } else {
        Some(unwrapped)
    }?;
    string_literal_value(parsed, literal)
}
