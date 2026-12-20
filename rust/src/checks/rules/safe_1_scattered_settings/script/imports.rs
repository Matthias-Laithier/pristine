use super::model::DECLARING_SCOPES;
use super::model::{Bindings, CjsSourceTable, NameSet, ScriptSources};
use super::syntax::unwrap_script_expr;
use crate::checks::boundaries::data_flow::common::{
    first_non_comment_child, non_comment_children, script_string_literal,
};
use crate::checks::rules::safe_1_scattered_settings::shared::{NodeCache, ancestors};
use crate::clients::script_calls::{ScriptScopes, VAR_SCOPES, bound_names};
use crate::syntax::{ParsedFile, named_children};
use rustc_hash::FxHashMap;
use tree_sitter::Node;

pub(crate) fn import_require_bindings(parsed: &ParsedFile, nodes: &NodeCache<'_>) -> Bindings {
    if !parsed.text.contains("require") {
        return Bindings::default();
    }
    nodes
        .nodes(&["import_require_clause"])
        .filter_map(|clause| {
            let parts = non_comment_children(clause);
            if parts.len() < 2 {
                return None;
            }
            let name = parsed.text_of(Some(parts[0])).unwrap_or_default().to_string();
            let source = script_string_literal(parsed, Some(parts[1]))?;
            (!name.is_empty()).then_some((name, source))
        })
        .collect()
}
pub(crate) fn require_module_literal(parsed: &ParsedFile, node: Option<Node<'_>>) -> Option<String> {
    let inner = unwrap_script_expr(node)?;
    (inner.kind() == "call_expression" && parsed.text_of(inner.child_by_field_name("function")) == Some("require"))
        .then_some(())?;
    let args = inner.child_by_field_name("arguments")?;
    script_string_literal(parsed, first_non_comment_child(args))
}
pub(crate) fn require_source(parsed: &ParsedFile, declaration: Node<'_>) -> Option<(String, Option<String>)> {
    let value = unwrap_script_expr(declaration.child_by_field_name("value"))?;
    if let Some(source) = require_module_literal(parsed, Some(value)) {
        return Some((source, None));
    }
    if !matches!(value.kind(), "member_expression" | "subscript_expression") {
        return None;
    }
    let source = require_module_literal(parsed, value.child_by_field_name("object"))?;
    let property = if value.kind() == "member_expression" {
        parsed
            .text_of(value.child_by_field_name("property"))
            .map(str::to_string)
    } else {
        script_string_literal(
            parsed,
            value
                .child_by_field_name("index")
                .and_then(|index| unwrap_script_expr(Some(index))),
        )
    };
    property
        .filter(|property| !property.is_empty())
        .map(|property| (source, Some(property)))
}
fn namespace_identifier(parsed: &ParsedFile, clause: Node<'_>) -> Option<String> {
    (clause.kind() == "import_clause").then_some(())?;
    let namespace = named_children(clause)
        .into_iter()
        .find(|child| child.kind() == "namespace_import")?;
    first_non_comment_child(namespace).map(|identifier| parsed.node_text(identifier).to_string())
}
pub(crate) fn namespace_import_names(parsed: &ParsedFile, nodes: &NodeCache<'_>) -> NameSet {
    if !parsed.text.contains("import") || !parsed.text.contains('*') {
        return NameSet::default();
    }
    nodes
        .nodes(&["import_statement"])
        .flat_map(named_children)
        .filter_map(|clause| namespace_identifier(parsed, clause))
        .collect()
}
pub(crate) fn owner_scope(node: Node<'_>, is_var: bool) -> Option<Node<'_>> {
    let targets: &[&str] = if is_var { VAR_SCOPES } else { DECLARING_SCOPES };
    ancestors(node)
        .into_iter()
        .find(|scope| targets.contains(&scope.kind()))
}
fn record_require_source(parsed: &ParsedFile, declaration: Node<'_>, cjs: &mut CjsSourceTable) {
    let Some((source, property)) = require_source(parsed, declaration) else {
        return;
    };
    let is_var = declaration
        .parent()
        .is_some_and(|parent| parent.kind() == "variable_declaration");
    let Some(owner) = owner_scope(declaration, is_var) else {
        return;
    };
    let left = declaration.child_by_field_name("name");
    let is_identifier = left.is_some_and(|left| left.kind() == "identifier");
    let is_namespace = property.is_none() && is_identifier;
    let base = property
        .as_ref()
        .map_or_else(|| source.clone(), |property| format!("{source}/{property}"));
    let bucket = cjs.entry(owner.id()).or_default();
    for name in bound_names(parsed, left) {
        let target = if is_namespace || (property.is_some() && is_identifier) {
            base.clone()
        } else {
            format!("{base}/{name}")
        };
        bucket.insert(name, (target, is_namespace));
    }
}
pub(crate) fn namespace_and_cjs_sources(parsed: &ParsedFile, nodes: &NodeCache<'_>) -> (NameSet, CjsSourceTable) {
    let namespaces = namespace_import_names(parsed, nodes);
    let mut cjs: CjsSourceTable = FxHashMap::default();
    if !parsed.text.contains("require") {
        return (namespaces, cjs);
    }
    for (name, source) in import_require_bindings(parsed, nodes) {
        cjs.entry(parsed.root().id()).or_default().insert(name, (source, true));
    }
    for declaration in nodes.nodes(&["variable_declarator"]) {
        record_require_source(parsed, declaration, &mut cjs);
    }
    (namespaces, cjs)
}
fn cjs_entry<'a>(sources: &'a ScriptSources<'_>, scope: Node<'_>, head: &str) -> Option<&'a (String, bool)> {
    sources.cjs.get(&scope.id()).and_then(|bucket| bucket.get(head))
}
fn declared_head(sources: &ScriptSources<'_>, scope: Node<'_>, head: &str) -> bool {
    scope.kind() != "program"
        && sources
            .declared_by_scope
            .get(&scope.id())
            .is_some_and(|declared| declared.contains(head))
}
pub(crate) fn resolved_callee_source(
    parsed: &ParsedFile,
    call: Node<'_>,
    head: &str,
    scopes: &mut ScriptScopes,
    sources: &ScriptSources<'_>,
) -> (Option<String>, bool) {
    let local = ancestors(call)
        .filter(|scope| DECLARING_SCOPES.contains(&scope.kind()))
        .find_map(|scope| {
            cjs_entry(sources, scope, head)
                .map(|entry| (Some(entry.0.clone()), entry.1))
                .or_else(|| declared_head(sources, scope, head).then_some((None, false)))
        });
    if let Some(resolved) = local {
        return resolved;
    }
    if scopes.is_shadowed(parsed, call, head, false) {
        return (None, false);
    }
    (sources.bindings.get(head).cloned(), sources.namespaces.contains(head))
}
