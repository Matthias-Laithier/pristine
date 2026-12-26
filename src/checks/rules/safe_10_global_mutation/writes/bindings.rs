use std::num::NonZeroU16;

use rustc_hash::{FxHashMap, FxHashSet};
use tree_sitter::{Node, TreeCursor};

use crate::syntax::fields::{FieldIds, field_ids};
use crate::syntax::{Language, ParsedFile, kind_id_for, named_children, node_text};

const BINDING_PARENTS: &[&str] = &[
    "parameters",
    "lambda_parameters",
    "pattern_list",
    "tuple_pattern",
    "list_splat_pattern",
    "as_pattern_target",
    "dictionary_splat_pattern",
    "typed_parameter",
    "formal_parameters",
    "array_pattern",
    "object_pattern",
    "pair_pattern",
    "rest_pattern",
    "assignment_pattern",
    "global_statement",
    "nonlocal_statement",
];
type FieldPicker = fn(&FieldIds) -> Option<NonZeroU16>;

const BINDING_FIELDS: &[(&str, FieldPicker)] = &[
    ("assignment", |f| f.left),
    ("for_statement", |f| f.left),
    ("for_in_clause", |f| f.left),
    ("for_in_statement", |f| f.left),
    ("named_expression", |f| f.name),
    ("default_parameter", |f| f.name),
    ("typed_default_parameter", |f| f.name),
    ("variable_declarator", |f| f.name),
    ("required_parameter", |f| f.pattern),
    ("optional_parameter", |f| f.pattern),
    ("function_declaration", |f| f.name),
    ("catch_clause", |f| f.parameter),
    ("arrow_function", |f| f.parameter),
];

type Spans<'a> = FxHashMap<&'a str, Vec<Node<'a>>>;

struct BindingTable {
    ident: u16,
    parents: Vec<u16>,
    fields: Vec<(u16, NonZeroU16)>,
}

impl BindingTable {
    fn for_language(language: Language) -> Self {
        let field_table = field_ids(language);
        let parents = BINDING_PARENTS
            .iter()
            .map(|kind| kind_id_for(language, kind))
            .filter(|&id| id != 0)
            .collect();
        let fields = BINDING_FIELDS
            .iter()
            .filter_map(|(kind, pick)| {
                let id = kind_id_for(language, kind);
                (id != 0).then_some((id, pick(field_table)?))
            })
            .collect();
        Self {
            ident: kind_id_for(language, "identifier"),
            parents,
            fields,
        }
    }

    fn record<'a>(&self, spans: &mut Spans<'a>, node: Option<Node<'a>>, names: &FxHashSet<&str>, text: &'a str) {
        let Some(node) = node.filter(|node| node.kind_id() == self.ident) else {
            return;
        };
        let name = node_text(text, node);
        if names.contains(name) {
            spans.entry(name).or_default().push(node);
        }
    }

    fn visit<'a>(&self, spans: &mut Spans<'a>, node: Node<'a>, names: &FxHashSet<&str>, text: &'a str) {
        let id = node.kind_id();
        if self.parents.contains(&id) {
            for child in named_children(node) {
                self.record(spans, Some(child), names, text);
            }
        }
        if let Some(&(_, field)) = self.fields.iter().find(|&&(kind, _)| kind == id) {
            self.record(spans, node.child_by_field_id(field.get()), names, text);
        }
    }
}

fn advance_cursor(cursor: &mut TreeCursor<'_>) -> bool {
    while !cursor.goto_next_sibling() {
        if !cursor.goto_parent() {
            return false;
        }
    }
    true
}

fn walk_scope_bindings<'a>(
    cursor: &mut TreeCursor<'a>,
    table: &BindingTable,
    spans: &mut Spans<'a>,
    names: &FxHashSet<&str>,
    text: &'a str,
) {
    loop {
        let node = cursor.node();
        if node.is_named() {
            table.visit(spans, node, names, text);
        }
        if node.is_named() && cursor.goto_first_child() {
            continue;
        }
        if !advance_cursor(cursor) {
            return;
        }
    }
}

pub(in crate::checks::rules::safe_10_global_mutation) fn binding_spans_in_scopes<'a>(
    parsed: &'a ParsedFile,
    scopes: &[Node<'a>],
    names: &FxHashSet<&str>,
) -> Spans<'a> {
    let text = parsed.text.as_str();
    let table = BindingTable::for_language(parsed.language);
    let mut spans: Spans<'a> = FxHashMap::default();
    for &scope in scopes {
        table.visit(&mut spans, scope, names, text);
        let mut cursor = scope.walk();
        if cursor.goto_first_child() {
            walk_scope_bindings(&mut cursor, &table, &mut spans, names, text);
        }
    }
    spans
}
