use std::borrow::Cow;

use tree_sitter::Node;

use crate::reports::findings::Severity;

use super::ParsedFile;
pub use super::parsing::compact_str;
use super::parsing::{compact_text, typed_subtree_nodes};

pub const UNKNOWN_ARGUMENT_KINDS: &[&str] = &["list_splat", "dictionary_splat", "spread_element"];

pub type Call<'tree, 'text> = (Node<'tree>, Cow<'text, str>, Vec<Node<'tree>>);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BoundedCall {
    pub bound: &'static str,
    pub position: Option<usize>,
    pub severity: Severity,
    pub fix: &'static str,
}

pub fn callee_of<'a>(text: &'a str, call: Node<'_>) -> Cow<'a, str> {
    compact_text(text, call.child_by_field_name("function"))
}

pub fn call_name<'a>(text: &'a str, call: Node<'_>) -> Cow<'a, str> {
    callee_of(text, call)
}

pub fn calls_of<'a>(source: &'a ParsedFile, call_kind: &str) -> Vec<Call<'a, 'a>> {
    source
        .nodes_of(&[call_kind])
        .into_iter()
        .filter_map(|node| {
            let arguments = node.child_by_field_name("arguments")?;
            let mut cursor = arguments.walk();
            let values = arguments.named_children(&mut cursor).collect();
            Some((node, callee_of(&source.text, node), values))
        })
        .collect()
}

pub fn calls_in<'tree, 'text>(text: &'text str, source: Node<'tree>, call_kind: &str) -> Vec<Call<'tree, 'text>> {
    typed_subtree_nodes(source, &[call_kind])
        .into_iter()
        .filter_map(|node| {
            let arguments = node.child_by_field_name("arguments")?;
            let mut cursor = arguments.walk();
            let values = arguments.named_children(&mut cursor).collect();
            Some((node, callee_of(text, node), values))
        })
        .collect()
}

pub fn has_unknown_argument(arguments: &[Node<'_>]) -> bool {
    arguments
        .iter()
        .any(|argument| UNKNOWN_ARGUMENT_KINDS.contains(&argument.kind()))
}

impl ParsedFile {
    pub fn call_name<'a>(&'a self, call: Node<'_>) -> Cow<'a, str> {
        call_name(&self.text, call)
    }

    pub fn callee_of<'a>(&'a self, call: Node<'_>) -> Cow<'a, str> {
        callee_of(&self.text, call)
    }

    pub fn calls_of<'a>(&'a self, call_kind: &str) -> Vec<Call<'a, 'a>> {
        calls_of(self, call_kind)
    }
}
