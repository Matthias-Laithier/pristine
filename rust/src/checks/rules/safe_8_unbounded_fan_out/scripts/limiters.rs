use rustc_hash::FxHashSet;
use tree_sitter::Node;

use crate::checks::boundaries::execution_a::common::{self, Bindings};
use crate::clients::script_calls::ScriptScopes;
use crate::syntax::parsing::{subtree_nodes, typed_subtree_nodes};
use crate::syntax::{ParsedFile, named_children};

fn limiter_names(parsed: &ParsedFile, factories: &FxHashSet<&str>, scopes: &mut ScriptScopes) -> FxHashSet<String> {
    typed_subtree_nodes(parsed.root(), &["variable_declarator"])
        .into_iter()
        .filter_map(|node| {
            let value = node
                .child_by_field_name("value")
                .filter(|value| value.kind() == "call_expression")?;
            let callee = common::callee(parsed, value);
            let name = node.child_by_field_name("name")?;
            (factories.contains(callee.as_ref()) && !scopes.is_shadowed(parsed, value, callee.as_ref(), false))
                .then(|| parsed.node_text(name).to_string())
        })
        .collect()
}

pub(super) fn callback_uses_limiter(
    parsed: &ParsedFile,
    mapped: Node<'_>,
    bindings: &Bindings,
    scopes: &mut ScriptScopes,
) -> bool {
    let factories: FxHashSet<&str> = bindings
        .iter()
        .filter(|(_, target)| target.as_str() == "p-limit/default")
        .map(|(name, _)| name.as_str())
        .collect();
    if factories.is_empty() {
        return false;
    }
    let limiters = limiter_names(parsed, &factories, scopes);
    mapped
        .child_by_field_name("arguments")
        .and_then(|arguments| named_children(arguments).first().copied())
        .is_some_and(|callback| {
            subtree_nodes(callback).into_iter().any(|node| {
                node.kind() == "call_expression" && limiters.contains(common::callee(parsed, node).as_ref())
            })
        })
}
