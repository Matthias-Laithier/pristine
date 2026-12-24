use std::borrow::Cow;
use std::num::NonZeroU16;

use tree_sitter::{Node, TreeCursor};

use super::ParsedFile;
use super::fields::{child_by_field_id, field_ids, field_ids_for_node};
pub use super::parsing::compact_str;
use super::parsing::{compact_text, typed_subtree_nodes};
use super::splat::named_children_with_cursor;

mod arguments;
pub use arguments::{BoundedCall, UNKNOWN_ARGUMENT_KINDS, has_unknown_argument};

pub type Call<'tree, 'text> = (Node<'tree>, Cow<'text, str>, Vec<Node<'tree>>);

#[inline]
fn callee_of_with_fields<'a>(text: &'a str, call: Node<'_>, function_field: Option<NonZeroU16>) -> Cow<'a, str> {
    compact_text(text, child_by_field_id(call, function_field))
}

pub fn callee_of<'a>(text: &'a str, call: Node<'_>) -> Cow<'a, str> {
    let function = field_ids_for_node(call).map_or_else(
        || call.child_by_field_name("function"),
        |ids| child_by_field_id(call, ids.function),
    );
    compact_text(text, function)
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
    let arguments = child_by_field_id(node, arguments_field)?;
    let values = named_children_with_cursor(arguments, cursor);
    let callee = callee_of_with_fields(text, node, function_field);
    Some((node, callee, values))
}

fn collect_calls_with_fields<'tree, 'text>(
    text: &'text str,
    root: Node<'tree>,
    nodes: Vec<Node<'tree>>,
    function_field: Option<NonZeroU16>,
    arguments_field: Option<NonZeroU16>,
) -> Vec<Call<'tree, 'text>> {
    if nodes.is_empty() {
        return Vec::new();
    }
    let mut cursor = root.walk();
    let mut out = Vec::with_capacity(nodes.len());
    for node in nodes {
        if let Some(call) = call_parts_with_fields(text, node, function_field, arguments_field, &mut cursor) {
            out.push(call);
        }
    }
    out
}

fn collect_calls<'tree, 'text>(
    text: &'text str,
    root: Node<'tree>,
    nodes: Vec<Node<'tree>>,
) -> Vec<Call<'tree, 'text>> {
    if nodes.is_empty() {
        return Vec::new();
    }
    let (function_field, arguments_field) = match field_ids_for_node(root) {
        Some(ids) => (ids.function, ids.arguments),
        None => {
            let language = root.language();
            (
                language.field_id_for_name("function"),
                language.field_id_for_name("arguments"),
            )
        }
    };
    collect_calls_with_fields(text, root, nodes, function_field, arguments_field)
}

pub fn calls_of<'a>(source: &'a ParsedFile, call_kind: &str) -> Vec<Call<'a, 'a>> {
    let nodes = source.nodes_of(&[call_kind]);
    let fields = field_ids(source.language);
    collect_calls_with_fields(&source.text, source.root(), nodes, fields.function, fields.arguments)
}

pub fn calls_in<'tree, 'text>(text: &'text str, source: Node<'tree>, call_kind: &str) -> Vec<Call<'tree, 'text>> {
    let nodes = typed_subtree_nodes(source, &[call_kind]);
    collect_calls(text, source, nodes)
}

impl ParsedFile {
    pub fn call_name<'a>(&'a self, call: Node<'_>) -> Cow<'a, str> {
        self.callee_of(call)
    }

    pub fn callee_of<'a>(&'a self, call: Node<'_>) -> Cow<'a, str> {
        callee_of_with_fields(&self.text, call, field_ids(self.language).function)
    }

    pub fn calls_of<'a>(&'a self, call_kind: &str) -> Vec<Call<'a, 'a>> {
        calls_of(self, call_kind)
    }
}
