use std::borrow::Cow;
use std::num::NonZeroU16;

use tree_sitter::{Node, TreeCursor};

use super::ParsedFile;
pub use super::parsing::compact_str;
use super::parsing::{compact_text, typed_subtree_nodes};

mod arguments;
pub use arguments::{BoundedCall, UNKNOWN_ARGUMENT_KINDS, has_unknown_argument};

pub type Call<'tree, 'text> = (Node<'tree>, Cow<'text, str>, Vec<Node<'tree>>);

pub fn callee_of<'a>(text: &'a str, call: Node<'_>) -> Cow<'a, str> {
    compact_text(text, call.child_by_field_name("function"))
}

pub fn call_name<'a>(text: &'a str, call: Node<'_>) -> Cow<'a, str> {
    callee_of(text, call)
}

fn call_parts_with_fields<'tree, 'text>(
    text: &'text str,
    node: Node<'tree>,
    function_field: Option<NonZeroU16>,
    arguments_field: Option<NonZeroU16>,
    cursor: &mut TreeCursor<'tree>,
) -> Option<Call<'tree, 'text>> {
    let arguments = arguments_field.and_then(|id| node.child_by_field_id(id.get()))?;
    cursor.reset(arguments);
    let values = arguments.named_children(cursor).collect();
    let callee = compact_text(text, function_field.and_then(|id| node.child_by_field_id(id.get())));
    Some((node, callee, values))
}

fn collect_calls<'tree, 'text>(
    text: &'text str,
    root: Node<'tree>,
    nodes: Vec<Node<'tree>>,
) -> Vec<Call<'tree, 'text>> {
    if nodes.is_empty() {
        return Vec::new();
    }
    let language = root.language();
    let function_field = language.field_id_for_name("function");
    let arguments_field = language.field_id_for_name("arguments");
    let mut cursor = root.walk();
    let mut out = Vec::with_capacity(nodes.len());
    for node in nodes {
        if let Some(call) = call_parts_with_fields(text, node, function_field, arguments_field, &mut cursor) {
            out.push(call);
        }
    }
    out
}

pub fn calls_of<'a>(source: &'a ParsedFile, call_kind: &str) -> Vec<Call<'a, 'a>> {
    let nodes = source.nodes_of(&[call_kind]);
    collect_calls(&source.text, source.root(), nodes)
}

pub fn calls_in<'tree, 'text>(text: &'text str, source: Node<'tree>, call_kind: &str) -> Vec<Call<'tree, 'text>> {
    let nodes = typed_subtree_nodes(source, &[call_kind]);
    collect_calls(text, source, nodes)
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
