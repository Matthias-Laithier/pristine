use rustc_hash::{FxHashMap, FxHashSet};
use tree_sitter::Node;

use super::{HandlerScope, RETURN_KEYWORD};
use crate::checks::boundaries::execution_a::common::{compact_node, normalized};
use crate::syntax::parsing::module_statements;
use crate::syntax::{ParsedFile, named_children};

pub fn returned_values(defaults: &FxHashSet<&'static str>) -> FxHashSet<String> {
    defaults
        .iter()
        .filter_map(|body| body.strip_prefix(RETURN_KEYWORD))
        .map(str::to_string)
        .collect()
}

pub fn is_default_return_candidate(
    parsed: &ParsedFile,
    last: Node<'_>,
    defaults: &FxHashSet<&'static str>,
) -> Option<String> {
    let result = (last.kind() == "return_statement").then(|| normalized(parsed, last))?;
    (defaults.contains(result.as_str())
        || (last.named_child_count() == 1 && last.named_child(0).is_some_and(|child| child.kind() == "identifier")))
    .then_some(result)
}

pub fn logged_default(
    parsed: &ParsedFile,
    log_fns: &[Node<'_>],
    result: &str,
    defaults: &FxHashSet<&'static str>,
    scope: &HandlerScope,
) -> Option<String> {
    if !log_fns
        .iter()
        .all(|function| scope.logging_callees.contains(compact_node(parsed, *function).as_str()))
    {
        return None;
    }
    let returned = result.strip_prefix(RETURN_KEYWORD).unwrap_or(result);
    let is_default = defaults.contains(result) || (returned != result && scope.default_constants.contains(returned));
    is_default.then(|| result.to_string())
}

fn default_constant(
    parsed: &ParsedFile,
    statement: Node<'_>,
    names: &FxHashMap<String, usize>,
    default_values: &FxHashSet<String>,
    left_field: &str,
    right_field: &str,
) -> Option<String> {
    let left = statement
        .child_by_field_name(left_field)
        .filter(|left| left.kind() == "identifier")?;
    let right = statement.child_by_field_name(right_field)?;
    let name = parsed.node_text(left);
    (default_values.contains(normalized(parsed, right).as_str()) && names.get(name).copied().unwrap_or(0) == 1)
        .then(|| name.to_string())
}

pub fn python_default_constants(
    parsed: &ParsedFile,
    counts: &FxHashMap<String, usize>,
    default_values: &FxHashSet<String>,
    left_field: &str,
    right_field: &str,
    assignment_kind: &str,
) -> FxHashSet<String> {
    module_statements(parsed.root())
        .into_iter()
        .filter(|statement| statement.kind() == assignment_kind)
        .filter_map(|statement| default_constant(parsed, statement, counts, default_values, left_field, right_field))
        .collect()
}

pub fn script_default_constants(
    parsed: &ParsedFile,
    names: &FxHashMap<String, usize>,
    default_values: &FxHashSet<String>,
) -> FxHashSet<String> {
    module_statements(parsed.root())
        .into_iter()
        .filter(|statement| {
            statement.kind() == "lexical_declaration" && statement.child(0).is_some_and(|child| child.kind() == "const")
        })
        .flat_map(named_children)
        .filter_map(|declarator| default_constant(parsed, declarator, names, default_values, "name", "value"))
        .collect()
}
