use super::super::imports::require_module_literal;
use super::super::model::{
    Bindings, GLOBAL_OWNERS, NameSet, PROCESS_ENV_IMPORT_TARGETS, PROCESS_REQUIRE_SOURCES, PROCESS_TARGETS,
};
use super::super::syntax::{member_or_index_name, unwrap_script_expr};
use crate::clients::script_calls::ScriptScopes;
use crate::syntax::ParsedFile;
use tree_sitter::Node;

pub(crate) fn is_require_process_call(parsed: &ParsedFile, node: Option<Node<'_>>) -> bool {
    require_module_literal(parsed, node).is_some_and(|source| PROCESS_REQUIRE_SOURCES.contains(&source.as_str()))
}

pub(crate) fn is_global_process(parsed: &ParsedFile, inner: Node<'_>, scopes: &mut ScriptScopes) -> bool {
    let (object, key) = member_or_index_name(parsed, inner);
    let Some(owner) = (key.as_deref() == Some("process"))
        .then(|| object.and_then(|object| unwrap_script_expr(Some(object))))
        .flatten()
    else {
        return false;
    };
    let owner_name = parsed.node_text(owner);
    GLOBAL_OWNERS.contains(&owner_name) && !scopes.is_shadowed(parsed, owner, owner_name, false)
}

fn process_identifier(
    parsed: &ParsedFile,
    inner: Node<'_>,
    bindings: &Bindings,
    scopes: &mut ScriptScopes,
    proc_vars: &NameSet,
) -> bool {
    let name = parsed.node_text(inner);
    if proc_vars.contains(name) {
        return true;
    }
    if scopes.is_shadowed(parsed, inner, name, false) {
        return false;
    }
    match bindings.get(name) {
        Some(target) => PROCESS_TARGETS.contains(&target.as_str()),
        None => name == "process",
    }
}

pub(crate) fn real_process_node(
    parsed: &ParsedFile,
    node: Option<Node<'_>>,
    bindings: &Bindings,
    scopes: &mut ScriptScopes,
    proc_vars: &NameSet,
) -> bool {
    let mut inner = unwrap_script_expr(node);
    while let Some(current) = inner.filter(|current| current.kind() == "assignment_expression") {
        inner = unwrap_script_expr(current.child_by_field_name("right"));
    }
    let Some(inner) = inner else {
        return false;
    };
    if is_require_process_call(parsed, Some(inner)) || is_global_process(parsed, inner, scopes) {
        return true;
    }
    if inner.kind() != "identifier" {
        return false;
    }
    process_identifier(parsed, inner, bindings, scopes, proc_vars)
}

pub(crate) fn real_process_env(
    parsed: &ParsedFile,
    node: Option<Node<'_>>,
    bindings: &Bindings,
    scopes: &mut ScriptScopes,
    proc_vars: &NameSet,
) -> bool {
    let Some(inner) = unwrap_script_expr(node) else {
        return false;
    };
    if matches!(inner.kind(), "identifier" | "shorthand_property_identifier") {
        let name = parsed.node_text(inner);
        return bindings
            .get(name)
            .is_some_and(|target| PROCESS_ENV_IMPORT_TARGETS.contains(&target.as_str()))
            && !scopes.is_shadowed(parsed, inner, name, false);
    }
    let (object, key) = member_or_index_name(parsed, inner);
    key.as_deref() == Some("env") && real_process_node(parsed, object, bindings, scopes, proc_vars)
}

pub(crate) fn could_be_process_env(parsed: &ParsedFile, node: Option<Node<'_>>, bindings: &Bindings) -> bool {
    let Some(inner) = unwrap_script_expr(node) else {
        return false;
    };
    if matches!(inner.kind(), "identifier" | "shorthand_property_identifier") {
        return bindings
            .get(parsed.node_text(inner))
            .is_some_and(|target| PROCESS_ENV_IMPORT_TARGETS.contains(&target.as_str()));
    }
    member_or_index_name(parsed, inner).1.as_deref() == Some("env")
}
