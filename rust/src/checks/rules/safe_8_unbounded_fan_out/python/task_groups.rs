use rustc_hash::FxHashSet;
use tree_sitter::Node;

use crate::checks::boundaries::execution_a::common::{self, Bindings, compact};
use crate::syntax::python_scopes::ancestors;
use crate::syntax::{COMPREHENSION_KINDS, NESTED_SCOPE_KINDS, ParsedFile, named_children};

const TASK_GROUPS: &[&str] = &["asyncio.TaskGroup", "anyio.create_task_group"];
const SPAWN_METHODS: &[&str] = &["create_task", "start_soon"];

fn task_group_alias(parsed: &ParsedFile, item: Node<'_>, bindings: &Bindings) -> Option<String> {
    let value = item
        .child_by_field_name("value")
        .filter(|value| value.kind() == "as_pattern")?;
    let callee = compact(
        parsed,
        named_children(value)
            .first()
            .copied()
            .and_then(|node| node.child_by_field_name("function")),
    );
    let is_group =
        common::qualified(&callee, bindings).is_some_and(|qualified| TASK_GROUPS.contains(&qualified.as_str()));
    if !is_group {
        return None;
    }
    let alias = value.child_by_field_name("alias")?;
    Some(parsed.node_text(alias).to_string())
}

fn spawning_loop<'a>(call: Node<'a>, boundary: Node<'a>, is_unbounded: &impl Fn(Node<'a>) -> bool) -> Option<Node<'a>> {
    for scope in ancestors(call) {
        if scope.id() == boundary.id() || NESTED_SCOPE_KINDS.contains(&scope.kind()) {
            return None;
        }
        if (scope.kind() == "for_statement" || COMPREHENSION_KINDS.contains(&scope.kind())) && is_unbounded(scope) {
            return Some(scope);
        }
    }
    None
}

fn spawns_in_task_group<'a>(
    parsed: &ParsedFile,
    statement: Node<'a>,
    alias: &str,
    is_unbounded: &impl Fn(Node<'a>) -> bool,
) -> Vec<(Node<'a>, Node<'a>)> {
    let spawners: FxHashSet<String> = SPAWN_METHODS.iter().map(|method| format!("{alias}.{method}")).collect();
    crate::syntax::calls::calls_in(&parsed.text, statement, "call")
        .into_iter()
        .filter(|(_, callee, _)| spawners.contains(callee.as_ref()))
        .filter_map(|(spawn, _, _)| spawning_loop(spawn, statement, is_unbounded).map(|loop_node| (spawn, loop_node)))
        .collect()
}

pub(super) fn task_group_candidates<'a>(
    parsed: &ParsedFile,
    bindings: &Bindings,
    item: Node<'a>,
    is_unbounded: impl Fn(Node<'a>) -> bool,
    out: &mut Vec<(Node<'a>, Node<'a>)>,
) {
    let Some(alias) = task_group_alias(parsed, item, bindings) else {
        return;
    };
    if let Some(statement) = item.parent().and_then(|parent| parent.parent()) {
        out.extend(spawns_in_task_group(parsed, statement, &alias, &is_unbounded));
    }
}
