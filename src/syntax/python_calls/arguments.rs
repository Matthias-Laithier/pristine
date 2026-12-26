use std::collections::HashMap;

use tree_sitter::Node;

use super::{KEYWORD_ARGUMENT_KIND, UNKNOWN_ARGUMENT_KINDS};
use crate::syntax::calls::BoundedCall;
use crate::syntax::fields::{child_by_field_id, field_ids};
use crate::syntax::{Language, node_text};

pub fn positional_arguments<'a>(arguments: &[Node<'a>]) -> Vec<Node<'a>> {
    arguments
        .iter()
        .copied()
        .filter(|argument| argument.kind() != KEYWORD_ARGUMENT_KIND)
        .collect()
}

fn keyword_pair<'a>(text: &str, argument: Node<'a>) -> Option<(String, Node<'a>)> {
    if argument.kind() != KEYWORD_ARGUMENT_KIND {
        return None;
    }
    let fields = field_ids(Language::Python);
    let name =
        child_by_field_id(argument, fields.name).map_or_else(String::new, |node| node_text(text, node).to_string());
    let value = child_by_field_id(argument, fields.value).unwrap_or(argument);
    Some((name, value))
}

pub fn keyword_values<'a>(text: &str, arguments: &[Node<'a>]) -> HashMap<String, Node<'a>> {
    arguments
        .iter()
        .filter_map(|argument| keyword_pair(text, *argument))
        .collect()
}

pub fn keyword_arguments<'a>(text: &str, arguments: &[Node<'a>]) -> HashMap<String, Node<'a>> {
    keyword_values(text, arguments)
}

fn argument_names_match(text: &str, argument: Node<'_>, call: &BoundedCall) -> Option<bool> {
    let fields = field_ids(Language::Python);
    let name = child_by_field_id(argument, fields.name).map(|node| node_text(text, node))?;
    if name != call.bound {
        return None;
    }
    let value = child_by_field_id(argument, fields.value).unwrap_or(argument);
    Some(node_text(text, value) != "None")
}

pub fn has_bound(text: &str, arguments: &[Node<'_>], call: &BoundedCall) -> bool {
    let mut positional = 0;
    let mut unknown = false;
    for &argument in arguments {
        if argument.kind() != KEYWORD_ARGUMENT_KIND {
            positional += 1;
            unknown |= UNKNOWN_ARGUMENT_KINDS.contains(&argument.kind());
            continue;
        }
        if let Some(bound) = argument_names_match(text, argument, call) {
            return bound;
        }
    }
    call.position.is_some_and(|position| positional > position) || unknown
}
