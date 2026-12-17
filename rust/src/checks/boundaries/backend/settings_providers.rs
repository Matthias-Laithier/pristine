use rustc_hash::FxHashSet;
use tree_sitter::Node;

use crate::reports::findings::{Finding, Severity};
use crate::syntax::line_of;
use crate::syntax::python_scopes::{is_method, own_nodes};

use super::common::{
    Bindings, CALL, DECORATED, FUNCTION, Names, PY_SCOPE_BREAK, call_arg_or_kw, callee, children, decorator_expr,
    field_children, finding, qualified_callee, tail, text,
};

const PROVIDER_NAMES: &[&str] = &["get_settings", "get_config", "load_settings"];
const BASE_SETTINGS_TARGET: &str = "pydantic_settings.BaseSettings";

fn class_bases<'a>(parsed: &'a crate::syntax::ParsedFile, definition: Node<'_>) -> (&'a str, Vec<&'a str>) {
    let name = text(parsed, definition.child_by_field_name("name"));
    let bases = definition
        .child_by_field_name("superclasses")
        .map(children)
        .unwrap_or_default()
        .into_iter()
        .map(|base| parsed.node_text(base))
        .collect();
    (name, bases)
}

pub fn local_settings_classes<'a>(parsed: &'a crate::syntax::ParsedFile, bindings: &Bindings) -> Names<'a> {
    let classes: Vec<_> = parsed
        .nodes_of(&["class_definition"])
        .into_iter()
        .map(|definition| class_bases(parsed, definition))
        .collect();
    let mut found: Names<'a> = classes
        .iter()
        .filter(|(_, bases)| {
            bases
                .iter()
                .any(|base| qualified_callee(base, bindings).as_deref() == Some(BASE_SETTINGS_TARGET))
        })
        .map(|(name, _)| *name)
        .collect();
    loop {
        let added: Names<'a> = classes
            .iter()
            .filter(|(name, bases)| !found.contains(name) && bases.iter().any(|base| found.contains(base)))
            .map(|(name, _)| *name)
            .collect();
        if added.is_empty() {
            break;
        }
        found.extend(added);
    }
    found
}

fn is_settings_module(module: &str) -> bool {
    let lowered = module.to_lowercase();
    lowered == "pydantic_settings"
        || lowered.starts_with("pydantic_settings.")
        || lowered.contains("settings")
        || lowered.contains("config")
}

fn settings_import_names<'a>(parsed: &'a crate::syntax::ParsedFile, node: Node<'_>) -> Vec<&'a str> {
    let mut names = Vec::new();
    for entry in field_children(node, "name") {
        let imported = entry
            .child_by_field_name("name")
            .map(|name| parsed.node_text(name))
            .unwrap_or_else(|| parsed.node_text(entry));
        if imported.ends_with("Settings") {
            names.push(
                entry
                    .child_by_field_name("alias")
                    .map(|alias| parsed.node_text(alias))
                    .unwrap_or(imported),
            );
        }
    }
    names
}

fn imported_settings_classes<'a>(parsed: &'a crate::syntax::ParsedFile) -> Names<'a> {
    parsed
        .nodes_of(&["import_from_statement"])
        .into_iter()
        .filter(|node| is_settings_module(text(parsed, node.child_by_field_name("module_name"))))
        .flat_map(|node| settings_import_names(parsed, node))
        .collect()
}

fn is_zero_maxsize(parsed: &crate::syntax::ParsedFile, expr: Node<'_>) -> bool {
    if expr.kind() != CALL {
        return false;
    }
    call_arg_or_kw(parsed, expr, "maxsize", true).is_some_and(|maxsize| {
        matches!(
            super::common::trim_parens_space(parsed.node_text(maxsize)),
            "0" | "False"
        )
    })
}

pub fn has_cache_decorator(parsed: &crate::syntax::ParsedFile, function: Node<'_>, bindings: &Bindings) -> bool {
    let Some(parent) = function.parent().filter(|parent| parent.kind() == DECORATED) else {
        return false;
    };
    children(parent)
        .into_iter()
        .filter(|child| child.kind() == "decorator")
        .filter_map(decorator_expr)
        .any(|expr| {
            let raw = if expr.kind() == CALL {
                callee(parsed, expr)
            } else {
                std::borrow::Cow::Borrowed(parsed.node_text(expr))
            };
            let qualified = qualified_callee(&raw, bindings);
            match qualified.as_deref() {
                Some("functools.cache") => true,
                Some("functools.lru_cache") => !is_zero_maxsize(parsed, expr),
                _ => false,
            }
        })
}

fn depends_target<'a>(parsed: &'a crate::syntax::ParsedFile, call: Node<'_>) -> Option<&'a str> {
    if tail(&callee(parsed, call)) != "Depends" {
        return None;
    }
    call_arg_or_kw(parsed, call, "dependency", false)
        .and_then(|target| (target.kind() == "identifier").then(|| parsed.node_text(target)))
}

fn route_usage_names<F>(parsed: &crate::syntax::ParsedFile, is_route: &F) -> FxHashSet<String>
where
    F: Fn(Node<'_>) -> bool,
{
    let mut used = FxHashSet::default();
    if parsed.text.contains("Depends") {
        for call in parsed.nodes_of(&[CALL]) {
            if let Some(name) = depends_target(parsed, call) {
                used.insert(name.to_string());
            }
        }
    }
    for decorated in parsed.nodes_of(&[DECORATED]) {
        let Some(function) = decorated.child_by_field_name("definition") else {
            continue;
        };
        if function.kind() != FUNCTION || !is_route(function) {
            continue;
        }
        for node in own_nodes(function, PY_SCOPE_BREAK, None) {
            if node.kind() == CALL {
                used.insert(callee(parsed, node).into_owned());
            }
        }
    }
    used
}

fn assigned_settings_target<'a>(
    parsed: &'a crate::syntax::ParsedFile,
    node: Node<'_>,
    targets: &Names<'a>,
) -> Option<&'a str> {
    let left = node.child_by_field_name("left");
    let right = node.child_by_field_name("right")?;
    if right.kind() != CALL || !targets.contains(callee(parsed, right).as_ref()) {
        return None;
    }
    left.map(|left| parsed.node_text(left))
}

fn returns_settings_value(
    parsed: &crate::syntax::ParsedFile,
    node: Node<'_>,
    targets: &Names<'_>,
    assigned: &Names<'_>,
) -> bool {
    let Some(value) = node.named_child(0) else {
        return false;
    };
    (value.kind() == CALL && targets.contains(callee(parsed, value).as_ref()))
        || assigned.contains(parsed.node_text(value))
}

fn settings_instantiation<'a>(
    parsed: &'a crate::syntax::ParsedFile,
    body: Node<'a>,
    targets: &Names<'a>,
) -> (Option<String>, bool) {
    let body_text = parsed.node_text(body);
    if !targets.iter().any(|target| body_text.contains(target)) {
        return (None, false);
    }
    let mut first_hit = None;
    let mut assigned = Names::default();
    let mut returned = false;
    for node in own_nodes(body, PY_SCOPE_BREAK, None) {
        if node.kind() == CALL {
            let raw = callee(parsed, node);
            if targets.contains(raw.as_ref()) && first_hit.is_none() {
                first_hit = Some(raw.into_owned());
            }
        } else if node.kind() == "assignment"
            && let Some(name) = assigned_settings_target(parsed, node, targets)
        {
            assigned.insert(name);
        } else if node.kind() == "return_statement" && returns_settings_value(parsed, node, targets, &assigned) {
            returned = true;
        }
    }
    (first_hit, returned)
}

fn provider_finding(
    parsed: &crate::syntax::ParsedFile,
    check_id: &str,
    function: Node<'_>,
    function_name: &str,
    settings_name: &str,
) -> Finding {
    finding(
        parsed,
        line_of(function),
        check_id,
        Severity::Error,
        format!(
            "uncached settings provider '{function_name}' instantiates '{settings_name}()' on every call; decorate with @lru_cache so .env is parsed once"
        ),
    )
}

fn uncached_provider_finding(
    parsed: &crate::syntax::ParsedFile,
    check_id: &str,
    function: Node<'_>,
    local_settings: &Names<'_>,
    imported_settings: &Names<'_>,
    used: &FxHashSet<String>,
) -> Option<Finding> {
    let body = function.child_by_field_name("body")?;
    let function_name = text(parsed, function.child_by_field_name("name"));
    if !local_settings.is_empty() {
        let (local_hit, returns_local) = settings_instantiation(parsed, body, local_settings);
        if let Some(hit) = local_hit
            && (returns_local || PROVIDER_NAMES.contains(&function_name) || used.contains(function_name))
        {
            return Some(provider_finding(parsed, check_id, function, function_name, &hit));
        }
    }
    if !imported_settings.is_empty()
        && PROVIDER_NAMES.contains(&function_name)
        && used.contains(function_name)
        && let (Some(hit), _) = settings_instantiation(parsed, body, imported_settings)
    {
        return Some(provider_finding(parsed, check_id, function, function_name, &hit));
    }
    None
}

pub fn provider_findings<F>(
    parsed: &crate::syntax::ParsedFile,
    check_id: &str,
    bindings: &Bindings,
    local_settings: &Names<'_>,
    is_route: F,
) -> Vec<Finding>
where
    F: Fn(Node<'_>) -> bool,
{
    let functions = parsed.nodes_of(&[FUNCTION]);
    if functions.is_empty() {
        return Vec::new();
    }
    let imported_settings = imported_settings_classes(parsed);
    if local_settings.is_empty()
        && (imported_settings.is_empty() || !PROVIDER_NAMES.iter().any(|name| parsed.text.contains(name)))
    {
        return Vec::new();
    }
    let used = route_usage_names(parsed, &is_route);
    let mut findings = Vec::new();
    for function in functions {
        if is_method(function) || is_route(function) || has_cache_decorator(parsed, function, bindings) {
            continue;
        }
        if let Some(found) =
            uncached_provider_finding(parsed, check_id, function, local_settings, &imported_settings, &used)
        {
            findings.push(found);
        }
    }
    findings
}
