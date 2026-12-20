use crate::syntax::children_by_field;
use crate::syntax::parsing::typed_subtree_nodes;
use crate::syntax::python_scopes::own_nodes;

use crate::checks::boundaries::backend::common::{
    Bindings, CALL, DECORATED, FUNCTION, Heads, Names, Node, PY_SCOPE_BREAK, ParsedFile, call_arg_or_kw, callee,
    children, qualified_callee, tail, text,
};

pub const BASE_SETTINGS_TARGET: &str = "pydantic_settings.BaseSettings";

fn class_bases<'a>(parsed: &'a ParsedFile, definition: Node<'_>) -> (&'a str, Vec<&'a str>) {
    let name = text(parsed, definition.child_by_field_name("name"));
    let bases = definition
        .child_by_field_name("superclasses")
        .map(children)
        .unwrap_or_default();
    (name, bases.into_iter().map(|base| parsed.node_text(base)).collect())
}

pub fn local_settings_classes<'a>(parsed: &'a ParsedFile, bindings: &Bindings) -> Names<'a> {
    let classes: Vec<_> = typed_subtree_nodes(parsed.root(), &["class_definition"])
        .into_iter()
        .map(|node| class_bases(parsed, node))
        .collect();
    let mut found: Names<'a> = classes
        .iter()
        .filter(|(_, bases)| bases.iter().any(|base| is_base_settings(base, bindings)))
        .map(|(name, _)| *name)
        .collect();
    loop {
        let added: Names<'a> = classes
            .iter()
            .filter(|entry| extends_found(entry, &found))
            .map(|(name, _)| *name)
            .collect();
        if added.is_empty() {
            return found;
        }
        found.extend(added);
    }
}

pub fn settings_classes<'a>(parsed: &'a ParsedFile, bindings: &Bindings, has_settings: bool) -> Names<'a> {
    let declares = has_settings && parsed.text.contains("BaseSettings") && parsed.text.contains("class");
    if declares {
        return local_settings_classes(parsed, bindings);
    }
    Names::default()
}

fn extends_found<'a>(entry: &&(&'a str, Vec<&'a str>), found: &Names<'a>) -> bool {
    let (name, bases) = entry;
    !found.contains(name) && bases.iter().any(|base| found.contains(base))
}

fn is_base_settings(base: &str, bindings: &Bindings) -> bool {
    qualified_callee(base, bindings).as_deref() == Some(BASE_SETTINGS_TARGET)
}

pub fn imported_settings_classes<'a>(parsed: &'a ParsedFile) -> Names<'a> {
    typed_subtree_nodes(parsed.root(), &["import_from_statement"])
        .into_iter()
        .filter(|node| is_settings_module(text(parsed, node.child_by_field_name("module_name"))))
        .flat_map(|node| settings_import_names(parsed, node))
        .collect()
}

fn is_settings_module(module: &str) -> bool {
    let module = module.to_lowercase();
    module.starts_with("pydantic_settings") || module.contains("settings") || module.contains("config")
}

fn settings_import_names<'a>(parsed: &'a ParsedFile, node: Node<'_>) -> Vec<&'a str> {
    let entries = children_by_field(node, "name");
    entries
        .into_iter()
        .filter_map(|entry| settings_import_name(parsed, entry))
        .collect()
}

fn settings_import_name<'a>(parsed: &'a ParsedFile, entry: Node<'_>) -> Option<&'a str> {
    let name = entry.child_by_field_name("name").map(|name| parsed.node_text(name));
    let imported = name.unwrap_or_else(|| parsed.node_text(entry));
    if !imported.ends_with("Settings") {
        return None;
    }
    let alias = entry.child_by_field_name("alias");
    Some(alias.map(|alias| parsed.node_text(alias)).unwrap_or(imported))
}

pub fn depends_target<'a>(parsed: &'a ParsedFile, call: Node<'_>) -> Option<&'a str> {
    if tail(&callee(parsed, call)) != "Depends" {
        return None;
    }
    let target = call_arg_or_kw(parsed, call, "dependency", false);
    target.and_then(|target| (target.kind() == "identifier").then(|| parsed.node_text(target)))
}

pub fn route_usage_names<F>(parsed: &ParsedFile, is_route: &F) -> Heads
where
    F: Fn(Node<'_>) -> bool,
{
    let mut used = Heads::default();
    if parsed.text.contains("Depends") {
        let depends = typed_subtree_nodes(parsed.root(), &[CALL])
            .into_iter()
            .filter_map(|call| depends_target(parsed, call));
        used.extend(depends.map(str::to_string));
    }
    let functions = typed_subtree_nodes(parsed.root(), &[DECORATED])
        .into_iter()
        .filter_map(|node| node.child_by_field_name("definition"));
    for function in functions.filter(|function| function.kind() == FUNCTION && is_route(*function)) {
        let calls = own_nodes(function, PY_SCOPE_BREAK, None);
        used.extend(
            calls
                .into_iter()
                .filter(|node| node.kind() == CALL)
                .map(|node| callee(parsed, node).into_owned()),
        );
    }
    used
}

pub fn assigned_settings_target<'a>(parsed: &'a ParsedFile, node: Node<'_>, targets: &Names<'a>) -> Option<&'a str> {
    let right = node.child_by_field_name("right")?;
    if right.kind() != CALL || !targets.contains(callee(parsed, right).as_ref()) {
        return None;
    }
    node.child_by_field_name("left").map(|left| parsed.node_text(left))
}

fn returns_settings_value(parsed: &ParsedFile, node: Node<'_>, targets: &Names<'_>, assigned: &Names<'_>) -> bool {
    let Some(value) = node.named_child(0) else {
        return false;
    };
    (value.kind() == CALL && targets.contains(callee(parsed, value).as_ref()))
        || assigned.contains(parsed.node_text(value))
}

fn instantiated_settings(parsed: &ParsedFile, node: Node<'_>, targets: &Names<'_>) -> Option<String> {
    if node.kind() != CALL {
        return None;
    }
    let raw = callee(parsed, node);
    targets.contains(raw.as_ref()).then(|| raw.into_owned())
}

pub fn settings_instantiation<'a>(
    parsed: &'a ParsedFile,
    body: Node<'a>,
    targets: &Names<'a>,
) -> (Option<String>, bool) {
    if !targets.iter().any(|target| parsed.node_text(body).contains(target)) {
        return (None, false);
    }
    let (mut hit, mut returned) = (None, false);
    let mut assigned = Names::default();
    for node in own_nodes(body, PY_SCOPE_BREAK, None) {
        hit = hit.or_else(|| instantiated_settings(parsed, node, targets));
        if node.kind() == "assignment"
            && let Some(name) = assigned_settings_target(parsed, node, targets)
        {
            assigned.insert(name);
        }
        if node.kind() == "return_statement" {
            returned |= returns_settings_value(parsed, node, targets, &assigned);
        }
    }
    (hit, returned)
}
