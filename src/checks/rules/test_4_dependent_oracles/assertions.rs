use super::PAIR_SIZE;
use crate::syntax::calls::callee_of;
use crate::syntax::fields::{child_by_field_id, field_ids};
use crate::syntax::parsing::subtree_nodes;
use crate::syntax::{Language, ParsedFile, kind_name, named_children};
use tree_sitter::Node;
pub(super) const FIX: &str = "compare against a hand-checked value or an independent invariant derived from the contract — do NOT use dummy assertions like assert True";
const IDENTITY_KINDS: &[&str] = &["true", "false", "none", "ellipsis", "identifier"];
const LITERAL_KINDS: &[&str] = &[
    "true",
    "false",
    "none",
    "ellipsis",
    "integer",
    "float",
    "unary_operator",
    "concatenated_string",
    "string",
    "string_start",
    "string_content",
    "string_end",
    "escape_sequence",
    "tuple",
    "list",
    "set",
    "dictionary",
    "pair",
    "parenthesized_expression",
];
const WRAPPER_KINDS: &[&str] = &["expression_statement", "parenthesized_expression"];
const ASSERT_STATEMENT: &str = "assert_statement";
const COMPARISON_KIND: &str = "comparison_operator";
const CALL_KIND: &str = "call";
const EQUAL_METHOD: &str = "self.assertEqual";
const IDENTITY_METHOD: &str = "self.assertIs";
pub(super) fn normalized(parsed: &ParsedFile, node: Node<'_>) -> String {
    parsed.node_text(node).split_whitespace().collect::<Vec<_>>().join(" ")
}
fn kind(node: Node<'_>) -> &'static str {
    kind_name(Language::Python, node.kind_id())
}
fn unwrapped(mut node: Node<'_>) -> Node<'_> {
    while WRAPPER_KINDS.contains(&kind(node)) {
        let Some(first) = node.named_child(0).filter(|_| node.named_child_count() == 1) else {
            return node;
        };
        node = first;
    }
    node
}
fn always_truthy_assert(parsed: &ParsedFile, node: Node<'_>) -> Option<String> {
    if kind(node) != ASSERT_STATEMENT {
        return None;
    }
    let condition = unwrapped(node.named_child(0)?);
    if matches!(kind(condition), "true" | "ellipsis") {
        return Some(format!(
            "assertion condition is always truthy literal '{}'",
            normalized(parsed, condition)
        ));
    }
    if kind(condition) == "integer" {
        let text = normalized(parsed, condition);
        let stripped = text.trim_start_matches(['+', '-']);
        if !matches!(stripped, "0" | "0x0" | "0b0" | "0o0") {
            return Some(format!("assertion condition is always truthy literal '{text}'"));
        }
    }
    let args_field = field_ids(Language::Python).arguments;
    let object_instance = kind(condition) == CALL_KIND
        && callee_of(&parsed.text, condition) == "isinstance"
        && child_by_field_id(condition, args_field).is_some_and(|arguments| {
            arguments.named_child_count() == PAIR_SIZE
                && arguments
                    .named_child(1)
                    .is_some_and(|second| normalized(parsed, second) == "object")
        });
    object_instance.then(|| "isinstance(..., object) is always true".to_string())
}
fn statement_pair<'a>(node: Node<'a>) -> Option<(Vec<Node<'a>>, &'a str)> {
    if kind(node) != ASSERT_STATEMENT {
        return None;
    }
    let condition = unwrapped(node.named_child(0)?);
    if kind(condition) != COMPARISON_KIND {
        return None;
    }
    let mut cursor = condition.walk();
    let operators: Vec<&str> = condition
        .children(&mut cursor)
        .filter(|child| !child.is_named())
        .map(kind)
        .collect();
    let [operator] = operators.as_slice() else {
        return None;
    };
    Some((named_children(condition), operator))
}
fn call_pair<'a>(parsed: &ParsedFile, node: Node<'a>) -> Option<(Vec<Node<'a>>, &'a str)> {
    if kind(node) != CALL_KIND {
        return None;
    }
    let operator = match callee_of(&parsed.text, node).as_ref() {
        EQUAL_METHOD => "==",
        IDENTITY_METHOD => "is",
        _ => return None,
    };
    let operands = child_by_field_id(node, field_ids(Language::Python).arguments).map_or_else(Vec::new, |arguments| {
        named_children(arguments).into_iter().take(PAIR_SIZE).collect()
    });
    Some((operands, operator))
}
pub(super) fn tautology_reason(parsed: &ParsedFile, node: Node<'_>) -> Option<String> {
    if let Some(reason) = always_truthy_assert(parsed, node) {
        return Some(reason);
    }
    let (operands, operator) = statement_pair(node).or_else(|| call_pair(parsed, node))?;
    if !matches!(operator, "==" | "is") || operands.len() != PAIR_SIZE {
        return None;
    }
    let (left, right) = (unwrapped(operands[0]), unwrapped(operands[1]));
    let left_text = normalized(parsed, left);
    let cannot_differ = if operator == "is" {
        IDENTITY_KINDS.contains(&kind(left))
    } else {
        subtree_nodes(left)
            .into_iter()
            .all(|node| LITERAL_KINDS.contains(&kind(node)))
    };
    if left_text != normalized(parsed, right) || !cannot_differ {
        return None;
    }
    Some(format!(
        "both sides of the assertion are the same expression '{left_text}'"
    ))
}
