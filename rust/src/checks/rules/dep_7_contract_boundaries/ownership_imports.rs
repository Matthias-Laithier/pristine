use super::shared::{CHECK_ID, external_imports, module_matches, ownership_message, resolve_call};
use crate::checks::composition::architecture_a::common::{dotted_name, import_name_pairs, python_module_prefix};
use crate::contract::{OwnershipRule, matches_glob};
use crate::imports::edges::SourceFile;
use crate::imports::python_statements::parse_python_ast;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::parsing::subtree_nodes;
use crate::syntax::python_calls::import_bindings_in;
use rustc_hash::FxHashMap;
use tree_sitter::Node;
fn record_from_import(node: Node<'_>, text: &str, bindings: &mut FxHashMap<String, String>) {
    let prefix = python_module_prefix(text, node);
    if prefix.is_empty() {
        return;
    }
    for (local, original) in import_name_pairs(text, node) {
        bindings.insert(local.to_string(), format!("{prefix}{original}"));
    }
}
fn import_bindings(root: Node<'_>, text: &str) -> FxHashMap<String, String> {
    let mut bindings: FxHashMap<String, String> = import_bindings_in(text, root).into_iter().collect();
    bindings.retain(|local, _| local != "*");
    for node in subtree_nodes(root) {
        if node.kind() == "future_import_statement" {
            record_from_import(node, text, &mut bindings);
        }
    }
    bindings
}
fn call_entry(
    node: Node<'_>,
    text: &str,
    bindings: &FxHashMap<String, String>,
) -> Option<(String, String, bool, usize)> {
    let function = node.child_by_field_name("function")?;
    let raw = dotted_name(text, function)?;
    Some(resolve_call(&raw, bindings, node.start_position().row + 1))
}
pub fn python_calls(text: &str) -> Vec<(String, String, bool, usize)> {
    let Some(tree) = parse_python_ast(text) else {
        return Vec::new();
    };
    let nodes = subtree_nodes(tree.root_node());
    let bindings = import_bindings(tree.root_node(), text);
    let mut found = Vec::new();
    for node in &nodes {
        if node.kind() == "call"
            && let Some(entry) = call_entry(*node, text, &bindings)
        {
            found.push(entry);
        }
    }
    found.sort_by(|left, right| left.3.cmp(&right.3).then_with(|| left.0.cmp(&right.0)));
    found
}
fn import_findings_at(source: &SourceFile, imported: &str, line: usize, rules: &[&OwnershipRule]) -> Vec<Finding> {
    rules
        .iter()
        .filter(|rule| rule.imports.iter().any(|pattern| module_matches(imported, pattern)))
        .map(|rule| {
            Finding::code(
                source.path.clone(),
                line,
                CHECK_ID,
                Severity::Error,
                ownership_message("import", imported, rule),
            )
        })
        .collect()
}
pub fn import_ownership_findings(source: &SourceFile, rules: &[&OwnershipRule]) -> Vec<Finding> {
    let import_rules: Vec<&OwnershipRule> = rules.iter().copied().filter(|rule| !rule.imports.is_empty()).collect();
    if import_rules.is_empty() {
        return Vec::new();
    }
    external_imports(source)
        .into_iter()
        .flat_map(|(imported, line)| import_findings_at(source, &imported, line, &import_rules))
        .collect()
}
pub fn active_rules<'a>(rules: &'a [OwnershipRule], relative: &str) -> Vec<&'a OwnershipRule> {
    rules
        .iter()
        .filter(|rule| !rule.only_in.iter().any(|pattern| matches_glob(relative, pattern)))
        .collect()
}
