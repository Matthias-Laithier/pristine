use super::flow_sources::qualified_callee;
use super::types::{Bindings, SETTINGS_BASES};
use crate::checks::rules::safe_1_scattered_settings::shared::NodeCache;
use crate::syntax::{ParsedFile, named_children};
use rustc_hash::{FxHashMap, FxHashSet};
use tree_sitter::Node;

fn module_matches(qualified: &str, module: &str) -> bool {
    qualified == module || qualified.strip_prefix(module).is_some_and(|rest| rest.starts_with('.'))
}

fn is_within(qualified: Option<&str>, modules: &[&str]) -> bool {
    qualified.is_some_and(|qualified| modules.iter().any(|module| module_matches(qualified, module)))
}

fn class_bases(parsed: &ParsedFile, node: Node<'_>) -> Vec<String> {
    node.child_by_field_name("superclasses")
        .map(named_children)
        .unwrap_or_default()
        .into_iter()
        .map(|base| parsed.node_text(base).to_string())
        .collect()
}

fn class_map(parsed: &ParsedFile, nodes: &NodeCache<'_>) -> FxHashMap<String, Vec<String>> {
    let mut classes: FxHashMap<String, Vec<String>> = FxHashMap::default();
    for node in nodes.nodes(&["class_definition"]) {
        let name = parsed
            .text_of(node.child_by_field_name("name"))
            .unwrap_or_default()
            .to_string();
        classes.insert(name, class_bases(parsed, node));
    }
    classes
}

fn has_settings_base(bases: Option<&Vec<String>>, settings: &FxHashSet<String>) -> bool {
    bases.is_some_and(|bases| bases.iter().any(|base| settings.contains(base)))
}

fn direct_settings(classes: &FxHashMap<String, Vec<String>>, bindings: &Bindings) -> FxHashSet<String> {
    classes
        .iter()
        .filter(|(_, bases)| {
            bases
                .iter()
                .any(|base| is_within(qualified_callee(base, bindings).as_deref(), SETTINGS_BASES))
        })
        .map(|(name, _)| name.clone())
        .collect()
}

pub fn defines_settings_class(parsed: &ParsedFile, bindings: &Bindings, nodes: &NodeCache<'_>) -> bool {
    if !parsed.text.contains("pydantic") || !nodes.has_kind("class_definition") {
        return false;
    }
    let classes = class_map(parsed, nodes);
    let mut settings = direct_settings(&classes, bindings);
    let mut pending: FxHashSet<String> = classes
        .keys()
        .filter(|name| !settings.contains(*name))
        .cloned()
        .collect();
    loop {
        let subclasses: FxHashSet<String> = pending
            .iter()
            .filter(|name| has_settings_base(classes.get(*name), &settings))
            .cloned()
            .collect();
        if subclasses.is_empty() {
            return !settings.is_empty();
        }
        settings.extend(subclasses.iter().cloned());
        pending.retain(|name| !subclasses.contains(name));
    }
}
