use std::borrow::Cow;

use tree_sitter::Node;

use super::MODULE_WRAPPER_FIELDS;
use crate::syntax::fields::{FieldIds, child_by_field_cached, child_by_field_with_ids, field_ids, field_ids_for_node};
use crate::syntax::kinds::{KindTable, kind_name_for_node, kind_table_for_ts, named_id_for_ts};
use crate::syntax::splat::{KindSet, collect_named, next_bounded};
use crate::syntax::{ASYNC_KINDS, FUNCTION_KINDS, ParsedFile, named_children, named_subtree, node_text};

pub const MODULE_EXPRESSION_KIND: &str = "expression_statement";
pub const ASYNC_KEYWORD: &str = "async";
pub const JSX_KINDS: &[&str] = &["jsx_element", "jsx_self_closing_element", "jsx_fragment"];

const ASYNC_SCAN_LIMIT: u32 = 3;
const FUNCTION_MODIFIERS_KIND: &str = "function_modifiers";

pub fn subtree_nodes<'a>(source: Node<'a>) -> Vec<Node<'a>> {
    named_subtree(source)
}

pub fn all_nodes(source: &ParsedFile) -> Vec<Node<'_>> {
    source.all_named_nodes()
}

pub fn typed_nodes<'a>(source: &'a ParsedFile, kinds: &[&str]) -> Vec<Node<'a>> {
    source.nodes_of(kinds)
}

pub fn typed_subtree_nodes<'a>(source: Node<'a>, kinds: &[&str]) -> Vec<Node<'a>> {
    if let &[kind] = kinds {
        let target = named_id_for_ts(&source.language(), kind);
        if target == 0 {
            return Vec::new();
        }
        let mut out = Vec::new();
        let mut cursor = source.walk();
        collect_named(&mut cursor, |id| id == target, &mut out);
        return out;
    }
    let kind_set = KindSet::from_kinds(&source.language(), kinds);
    if kind_set.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut cursor = source.walk();
    collect_named(&mut cursor, |id| kind_set.contains(id), &mut out);
    out
}

fn unwrapped_with_fields<'a>(mut node: Node<'a>, ids: Option<&FieldIds>) -> Node<'a> {
    loop {
        let kind = kind_name_for_node(node);
        let field = MODULE_WRAPPER_FIELDS
            .iter()
            .find(|(candidate, _)| *candidate == kind)
            .map(|(_, field)| *field);
        let Some(field) = field else {
            return node;
        };
        let Some(inner) = ids.map_or_else(
            || node.child_by_field_name(field),
            |fields| child_by_field_with_ids(node, fields, field),
        ) else {
            return node;
        };
        node = inner;
    }
}

pub fn unwrapped(node: Node<'_>) -> Node<'_> {
    unwrapped_with_fields(node, field_ids_for_node(node))
}

fn module_statements_with_fields<'a>(root: Node<'a>, ids: Option<&FieldIds>) -> Vec<Node<'a>> {
    let mut statements = Vec::new();
    for raw in named_children(root) {
        let statement = unwrapped_with_fields(raw, ids);
        if kind_name_for_node(statement) == MODULE_EXPRESSION_KIND {
            statements.extend(named_children(statement));
        } else {
            statements.push(statement);
        }
    }
    statements
}

pub fn module_statements<'a>(root: Node<'a>) -> Vec<Node<'a>> {
    module_statements_with_fields(root, field_ids_for_node(root))
}

pub fn top_level_statements(source: &ParsedFile) -> Vec<Node<'_>> {
    module_statements_with_fields(source.root(), Some(field_ids(source.language)))
}

pub fn compact_str(text: &str) -> Cow<'_, str> {
    let bytes = text.as_bytes();
    if bytes.iter().any(|&byte| byte <= b' ') && bytes.iter().any(|&byte| matches!(byte, b' ' | b'\n' | b'\t' | b'\r'))
    {
        let mut out = String::with_capacity(text.len());
        for part in text.split_whitespace() {
            out.push_str(part);
        }
        Cow::Owned(out)
    } else {
        Cow::Borrowed(text)
    }
}

pub fn compact_text<'a>(text: &'a str, node: Option<Node<'_>>) -> Cow<'a, str> {
    compact_str(node.map(|found| node_text(text, found)).unwrap_or(""))
}

fn contains_async_modifier(modifiers: Node<'_>) -> bool {
    (0..modifiers.child_count()).any(|index| {
        modifiers
            .child(index)
            .is_some_and(|child| kind_name_for_node(child) == ASYNC_KEYWORD)
    })
}

fn has_async_keyword(child: Node<'_>) -> bool {
    let kind = kind_name_for_node(child);
    kind == ASYNC_KEYWORD || (kind == FUNCTION_MODIFIERS_KIND && contains_async_modifier(child))
}

pub fn is_async(node: Node<'_>) -> bool {
    ASYNC_KINDS.contains(&kind_name_for_node(node))
        && (0..node.child_count().min(ASYNC_SCAN_LIMIT)).any(|index| node.child(index).is_some_and(has_async_keyword))
}

fn kind_set_with_table(table: Option<&KindTable>, language: &tree_sitter::Language, kinds: &[&str]) -> KindSet {
    let Some(table) = table else {
        return KindSet::from_kinds(language, kinds);
    };
    let ids: Vec<u16> = kinds.iter().map(|kind| table.named_id(kind)).collect();
    KindSet::from_ids(&ids)
}

pub fn owned_nodes<'a>(scope: Node<'a>, stop_kinds: &[&str]) -> Vec<Node<'a>> {
    let mut output = Vec::new();
    let mut cursor = scope.walk();
    if !cursor.goto_first_child() {
        return output;
    }
    let language = scope.language();
    let table = kind_table_for_ts(&language);
    let stops = kind_set_with_table(table, &language, stop_kinds);
    let mut depth = 1usize;
    loop {
        let node = cursor.node();
        let id = node.kind_id();
        let keep = node.is_named() && !stops.contains(id);
        if keep {
            output.push(node);
        }
        let descend = keep && table.is_none_or(|t| !t.is_leaf(id));
        if descend && cursor.goto_first_child() {
            depth += 1;
            continue;
        }
        if !next_bounded(&mut cursor, &mut depth, 1) {
            return output;
        }
    }
}

pub fn returns_jsx(function: Node<'_>) -> bool {
    let Some(body) = child_by_field_cached(function, "body") else {
        return false;
    };
    let language = body.language();
    let table = kind_table_for_ts(&language);
    let jsx = kind_set_with_table(table, &language, JSX_KINDS);
    if jsx.is_empty() {
        return false;
    }
    let nested = kind_set_with_table(table, &language, FUNCTION_KINDS);
    let mut cursor = body.walk();
    let mut depth = 0usize;
    loop {
        let node = cursor.node();
        let id = node.kind_id();
        if node.is_named() && jsx.contains(id) {
            return true;
        }
        let descend = node.is_named() && !table.is_some_and(|t| t.is_leaf(id)) && (depth == 0 || !nested.contains(id));
        if descend && cursor.goto_first_child() {
            depth += 1;
            continue;
        }
        if !next_bounded(&mut cursor, &mut depth, 0) {
            return false;
        }
    }
}
