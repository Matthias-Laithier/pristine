use rustc_hash::FxHashSet;
use tree_sitter::Node;

use crate::checks::boundaries::execution_a::common::{self, Bindings, compact};
use crate::syntax::calls::callee_of;
use crate::syntax::parsing::subtree_nodes;
use crate::syntax::{COMPREHENSION_KINDS, ParsedFile, named_children};

fn is_fan_out(parsed: &ParsedFile, spread: Node<'_>) -> bool {
    if spread.kind() == "call" {
        return compact(parsed, spread.child_by_field_name("function")) == "map";
    }
    if !COMPREHENSION_KINDS.contains(&spread.kind()) {
        return false;
    }
    let Some(element) = named_children(spread)
        .first()
        .copied()
        .filter(|element| element.kind() == "call")
    else {
        return false;
    };
    let callee = compact(parsed, element.child_by_field_name("function"));
    let head = callee.split('.').next().unwrap_or("");
    !named_children(spread)
        .into_iter()
        .filter(|clause| clause.kind() == "for_in_clause")
        .filter_map(|clause| clause.child_by_field_name("left"))
        .flat_map(subtree_nodes)
        .filter(|node| node.kind() == "identifier")
        .map(|node| parsed.node_text(node).to_string())
        .collect::<FxHashSet<String>>()
        .contains(head)
}

fn gather_call_loops<'a>(
    parsed: &'a ParsedFile,
    gather: Node<'a>,
    arguments: Vec<Node<'a>>,
) -> Vec<(Node<'a>, Node<'a>)> {
    arguments
        .into_iter()
        .filter(|argument| argument.kind() == "list_splat")
        .filter_map(|argument| named_children(argument).first().copied())
        .filter(|spread| is_fan_out(parsed, *spread))
        .map(|spread| (gather, spread))
        .collect()
}

pub(super) fn gather_candidates<'a>(
    parsed: &'a ParsedFile,
    bindings: &Bindings,
    call: Node<'a>,
    out: &mut Vec<(Node<'a>, Node<'a>)>,
) {
    let callee = callee_of(&parsed.text, call);
    if common::qualified(&callee, bindings).as_deref() == Some("asyncio.gather") {
        let args = call
            .child_by_field_name("arguments")
            .map(named_children)
            .unwrap_or_default();
        out.extend(gather_call_loops(parsed, call, args));
    }
}
