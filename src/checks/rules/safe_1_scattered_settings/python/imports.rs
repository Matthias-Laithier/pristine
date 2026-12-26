use super::super::branches::PY_FN_KINDS;
use super::types::{Bindings, IMPORT_OWNERS, LocalBindings};
use crate::checks::rules::safe_1_scattered_settings::shared::{NodeCache, ancestors};
use crate::syntax::{ParsedFile, named_children};
use rustc_hash::FxHashSet;
use tree_sitter::Node;

pub(crate) fn any_os_binding(module_bindings: &Bindings, local_bindings: &LocalBindings) -> bool {
    module_bindings
        .values()
        .chain(local_bindings.values().flat_map(|bindings| bindings.values()))
        .any(|value| value == "os" || value.starts_with("os."))
}

pub(crate) fn os_binding_heads<'a>(
    module_bindings: &'a Bindings,
    local_bindings: &'a LocalBindings,
) -> FxHashSet<&'a str> {
    module_bindings
        .iter()
        .chain(local_bindings.values().flat_map(|bindings| bindings.iter()))
        .filter(|(_, value)| *value == "os" || value.starts_with("os."))
        .map(|(key, _)| key.as_str())
        .collect()
}

fn plain_import_pair(parsed: &ParsedFile, child: Node<'_>) -> Option<(String, String)> {
    match child.kind() {
        "dotted_name" => {
            let name = parsed.node_text(child);
            let head = name.split('.').next().unwrap_or_default();
            (!name.is_empty()).then(|| (head.to_string(), head.to_string()))
        }
        "aliased_import" => {
            let target = parsed.text_of(child.child_by_field_name("name"))?;
            let alias = parsed.text_of(child.child_by_field_name("alias"))?;
            Some((alias.to_string(), target.to_string()))
        }
        _ => None,
    }
}

fn from_import_entries(parsed: &ParsedFile, statement: Node<'_>) -> Vec<(String, String)> {
    let Some(module) = statement
        .child_by_field_name("module_name")
        .filter(|module| !parsed.node_text(*module).is_empty())
    else {
        return Vec::new();
    };
    let module_text = parsed.node_text(module);
    let suffix = if module_text.ends_with('.') { "" } else { "." };
    let prefix = format!("{module_text}{suffix}");
    parsed
        .child_nodes_by_field(statement, "name")
        .into_iter()
        .map(|entry| {
            let original = entry.child_by_field_name("name").unwrap_or(entry);
            let local = entry.child_by_field_name("alias").unwrap_or(original);
            (
                parsed.node_text(local).to_string(),
                format!("{prefix}{}", parsed.node_text(original)),
            )
        })
        .collect()
}

fn import_statement_entries(parsed: &ParsedFile, statement: Node<'_>) -> Vec<(String, String)> {
    if statement.kind() == "import_statement" {
        named_children(statement)
            .into_iter()
            .filter_map(|child| plain_import_pair(parsed, child))
            .collect()
    } else {
        from_import_entries(parsed, statement)
    }
}

pub(crate) fn split_local_import_targets(
    parsed: &ParsedFile,
    statement: Node<'_>,
) -> (FxHashSet<String>, FxHashSet<String>) {
    import_statement_entries(parsed, statement).into_iter().fold(
        (FxHashSet::default(), FxHashSet::default()),
        |(mut cleared, mut proven), (name, target)| {
            if target == "os.environ" || target == "os.environb" {
                proven.insert(name);
            } else {
                cleared.insert(name);
            }
            (cleared, proven)
        },
    )
}

pub(crate) fn scoped_import_bindings(parsed: &ParsedFile, nodes: &NodeCache<'_>) -> (Bindings, LocalBindings) {
    let mut module_bindings = Bindings::default();
    let mut local_bindings: LocalBindings = LocalBindings::default();
    for statement in nodes.nodes(&["import_statement", "import_from_statement"]) {
        let entries = import_statement_entries(parsed, statement);
        if entries.is_empty() {
            continue;
        }
        let owner = ancestors(statement).find(|scope| IMPORT_OWNERS.contains(&scope.kind()));
        match owner {
            None => module_bindings.extend(entries),
            Some(owner) if owner.kind() != "class_definition" => {
                local_bindings.entry(owner.id()).or_default().extend(entries);
            }
            Some(_) => {}
        }
    }
    (module_bindings, local_bindings)
}

pub(crate) fn bindings_at<'a>(
    node: Node<'_>,
    module_bindings: &'a Bindings,
    local_bindings: &'a LocalBindings,
) -> std::borrow::Cow<'a, Bindings> {
    if local_bindings.is_empty() {
        return std::borrow::Cow::Borrowed(module_bindings);
    }
    let chain_scopes: Vec<usize> = ancestors(node)
        .filter(|scope| PY_FN_KINDS.contains(&scope.kind()) && local_bindings.contains_key(&scope.id()))
        .map(|scope| scope.id())
        .collect();
    if chain_scopes.is_empty() {
        return std::borrow::Cow::Borrowed(module_bindings);
    }
    let mut merged = module_bindings.clone();
    for scope_id in chain_scopes.into_iter().rev() {
        merged.extend(local_bindings[&scope_id].iter().map(|(k, v)| (k.clone(), v.clone())));
    }
    std::borrow::Cow::Owned(merged)
}
