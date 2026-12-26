use super::flow_sources::{no_arg_attribute_object, qualified_callee};
use super::types::{Bindings, DISCARDABLE_ENV_CALLS, ENVIRONMENT_CALLS, WRITE_CONTAINERS};
use crate::checks::boundaries::data_flow::common::{dotted_name, py_non_comment_children, unwrap_parens};
use crate::syntax::calls::callee_of;
use crate::syntax::fields::{child_by_field_id, field_ids};
use crate::syntax::python_calls::{keyword_values, positional_arguments};
use crate::syntax::{Language, ParsedFile};
use rustc_hash::FxHashSet;
use tree_sitter::Node;

pub(super) type ReadParts<'tree> = (Option<Node<'tree>>, Option<Node<'tree>>, bool);

fn is_discarded_call(node: Node<'_>) -> bool {
    node.parent()
        .is_some_and(|parent| matches!(parent.kind(), "expression_statement" | "block" | "module"))
}

pub(super) fn is_written_subscript(node: Node<'_>) -> bool {
    let mut current = node;
    loop {
        let Some(parent) = current.parent() else {
            return false;
        };
        if WRITE_CONTAINERS.contains(&parent.kind()) {
            current = parent;
            continue;
        }
        let field = matches!(parent.kind(), "assignment" | "augmented_assignment").then_some("left");
        return field
            .and_then(|field| parent.child_by_field_name(field))
            .is_some_and(|target| target == current)
            || parent.kind() == "delete_statement";
    }
}

fn unwrap_keys_view<'tree>(parsed: &ParsedFile, subject: Node<'tree>) -> Node<'tree> {
    let subject = unwrap_parens(Some(subject)).unwrap_or(subject);
    if subject.kind() != "call" {
        return subject;
    }
    no_arg_attribute_object(parsed, subject, "keys").unwrap_or(subject)
}

fn membership_subject_and_key<'tree>(parsed: &ParsedFile, node: Node<'tree>) -> Option<(Node<'tree>, Node<'tree>)> {
    let operands = py_non_comment_children(node);
    let has_membership = (0..node.child_count()).any(|index| {
        node.child(index)
            .is_some_and(|child| matches!(child.kind(), "in" | "not in"))
    });
    (operands.len() == 2 && has_membership).then(|| (unwrap_keys_view(parsed, operands[1]), operands[0]))
}

fn first_key_arg<'tree>(parsed: &ParsedFile, args: Node<'tree>) -> Option<Node<'tree>> {
    let children = py_non_comment_children(args);
    let positional = positional_arguments(&children);
    positional
        .first()
        .copied()
        .or_else(|| keyword_values(&parsed.text, &children).get("key").copied())
}

fn callee_name(parsed: &ParsedFile, node: Node<'_>) -> String {
    let function = unwrap_parens(node.child_by_field_name("function"));
    function
        .filter(|function| !dotted_name(parsed, Some(*function)).is_empty())
        .map_or_else(
            || callee_of(&parsed.text, node).to_string(),
            |function| dotted_name(parsed, Some(function)),
        )
}

fn env_call_read<'tree>(
    parsed: &ParsedFile,
    call: Node<'tree>,
    args: Node<'tree>,
    qualified: &str,
) -> Option<ReadParts<'tree>> {
    ENVIRONMENT_CALLS.contains(&qualified).then_some(())?;
    if DISCARDABLE_ENV_CALLS.contains(&qualified) && is_discarded_call(call) {
        return Some((None, None, false));
    }
    Some((None, first_key_arg(parsed, args), true))
}

fn attribute_read<'tree>(
    parsed: &ParsedFile,
    call: Node<'tree>,
    function: Option<Node<'tree>>,
    args: Node<'tree>,
) -> Option<ReadParts<'tree>> {
    let fields = field_ids(Language::Python);
    let function = function.filter(|function| function.kind() == "attribute")?;
    let attribute = parsed.text_of(child_by_field_id(function, fields.attribute))?;
    if !matches!(attribute, "get" | "pop" | "setdefault")
        || (matches!(attribute, "pop" | "setdefault") && is_discarded_call(call))
    {
        return None;
    }
    let object = child_by_field_id(function, fields.object);
    Some((object, first_key_arg(parsed, args), false))
}

fn call_read<'tree>(
    parsed: &ParsedFile,
    node: Node<'tree>,
    function: Option<Node<'tree>>,
    bindings: &Bindings,
    shadowed: &FxHashSet<String>,
) -> ReadParts<'tree> {
    let Some(args) = child_by_field_id(node, field_ids(Language::Python).arguments) else {
        return (None, None, false);
    };
    let callee = callee_name(parsed, node);
    let head = callee.split('.').next().unwrap_or_default();
    let qualified = if shadowed.contains(head) {
        None
    } else {
        qualified_callee(&callee, bindings)
    };
    qualified
        .as_deref()
        .and_then(|qualified| env_call_read(parsed, node, args, qualified))
        .or_else(|| attribute_read(parsed, node, function, args))
        .unwrap_or((None, None, false))
}

pub(super) fn read_subject_and_key<'tree>(
    parsed: &ParsedFile,
    node: Node<'tree>,
    bindings: &Bindings,
    shadowed: &FxHashSet<String>,
) -> ReadParts<'tree> {
    let fields = field_ids(Language::Python);
    match node.kind() {
        "comparison_operator" => {
            let (subject, key) = membership_subject_and_key(parsed, node).unzip();
            (subject, key, false)
        }
        "subscript" => (
            child_by_field_id(node, fields.value),
            node.child_by_field_name("subscript"),
            false,
        ),
        _ => {
            let function = unwrap_parens(child_by_field_id(node, fields.function));
            call_read(parsed, node, function, bindings, shadowed)
        }
    }
}
