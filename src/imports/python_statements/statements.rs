use tree_sitter::Node;

use super::model::{Grammar, PythonImport, grammar};
use super::text::fold_identifiers;
use crate::syntax::node_text;

fn split_relative_module(raw: &str) -> (usize, &str) {
    let level = raw.bytes().take_while(|byte| *byte == b'.').count();
    (level, &raw[level..])
}

fn import_alias_name<'a>(text: &'a str, node: Node<'_>, grammar: &Grammar) -> &'a str {
    if node.kind_id() == grammar.aliased_import {
        node.child_by_field_id(grammar.name_field)
            .map(|name| node_text(text, name))
            .unwrap_or("")
    } else {
        node_text(text, node)
    }
}

fn from_module<'a>(text: &str, node: Node<'a>, grammar: &Grammar) -> (Option<Node<'a>>, usize, String) {
    let module_node = node.child_by_field_id(grammar.module_name_field);
    let (level, module) = module_node
        .map(|module| split_relative_module(node_text(text, module)))
        .unwrap_or((0, ""));
    (module_node, level, fold_identifiers(module).into_owned())
}

fn alias_name(text: &str, child: Node<'_>, module_node: Option<Node<'_>>, grammar: &Grammar) -> Option<String> {
    let id = child.kind_id();
    if (id != grammar.dotted_name && id != grammar.aliased_import)
        || module_node.is_some_and(|module| module.id() == child.id())
    {
        return None;
    }
    Some(fold_identifiers(import_alias_name(text, child, grammar)).into_owned())
}

pub(super) fn from_import(text: &str, node: Node<'_>) -> PythonImport {
    let grammar = grammar();
    let (module_node, level, module) = from_module(text, node, grammar);
    let mut names = Vec::new();
    for child in (0..node.named_child_count() as u32).filter_map(|index| node.named_child(index)) {
        if let Some(name) = alias_name(text, child, module_node, grammar) {
            names.push(name);
        }
    }
    PythonImport {
        line: node.start_position().row + 1,
        level,
        module,
        names,
    }
}

pub(super) fn future_from_import(text: &str, node: Node<'_>) -> PythonImport {
    PythonImport {
        level: 0,
        module: String::from("__future__"),
        ..from_import(text, node)
    }
}

fn import_names<'a>(node: Node<'a>, grammar: &Grammar) -> impl Iterator<Item = Node<'a>> {
    (0..node.named_child_count() as u32)
        .filter_map(move |index| node.named_child(index))
        .filter(move |child| {
            let id = child.kind_id();
            id == grammar.dotted_name || id == grammar.aliased_import
        })
}

pub(super) fn push_plain_imports(text: &str, node: Node<'_>, found: &mut Vec<PythonImport>) {
    let line = node.start_position().row + 1;
    let grammar = grammar();
    for name in import_names(node, grammar) {
        found.push(PythonImport::bare(
            line,
            0,
            fold_identifiers(import_alias_name(text, name, grammar)).into_owned(),
        ));
    }
}

pub(super) fn record_statement(text: &str, node: Node<'_>, grammar: &Grammar, found: &mut Vec<PythonImport>) -> bool {
    let id = node.kind_id();
    if id == grammar.import_statement {
        push_plain_imports(text, node, found);
    } else if id == grammar.import_from_statement {
        found.push(from_import(text, node));
    } else if id == grammar.future_import_statement {
        found.push(future_from_import(text, node));
    } else {
        return false;
    }
    true
}

pub(super) fn extract_statement_imports(text: &str, root: Node<'_>) -> Vec<PythonImport> {
    let grammar = grammar();
    let mut found = Vec::new();
    let mut pending: Vec<Node<'_>> = Vec::with_capacity(16);
    push_statement_list(&mut pending, root);
    while let Some(node) = pending.pop() {
        if !record_statement(text, node, grammar, &mut found) {
            push_nested(node, &mut pending, grammar);
        }
    }
    found
}

pub(super) fn push_statement_list<'a>(pending: &mut Vec<Node<'a>>, statements: Node<'a>) {
    let mut cursor = statements.walk();
    pending.extend(statements.named_children(&mut cursor));
}

fn push_block<'a>(pending: &mut Vec<Node<'a>>, block: Option<Node<'a>>) {
    if let Some(block) = block {
        push_statement_list(pending, block);
    }
}

fn first_named_child<'a>(node: Node<'a>, kind_id: u16) -> Option<Node<'a>> {
    let mut cursor = node.walk();
    node.named_children(&mut cursor)
        .find(|child| child.kind_id() == kind_id)
}

fn push_alternatives<'a>(pending: &mut Vec<Node<'a>>, node: Node<'a>, grammar: &Grammar) {
    let Some(alternative) = node.child_by_field_id(grammar.alternative_field) else {
        return;
    };
    if alternative.kind_id() == grammar.else_clause {
        push_block(pending, alternative.child_by_field_id(grammar.body_field));
    } else {
        pending.push(alternative);
    }
}

fn push_try<'a>(node: Node<'a>, pending: &mut Vec<Node<'a>>, grammar: &Grammar) {
    push_block(pending, node.child_by_field_id(grammar.body_field));
    let mut handlers = Vec::new();
    let mut else_block = None;
    let mut finally_block = None;
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        let id = child.kind_id();
        if id == grammar.except_clause {
            handlers.push(child);
        } else if id == grammar.else_clause {
            else_block = child.child_by_field_id(grammar.body_field);
        } else if id == grammar.finally_clause {
            finally_block = first_named_child(child, grammar.block);
        }
    }
    push_block(pending, else_block);
    push_block(pending, finally_block);
    pending.extend(handlers);
}

pub(super) fn push_nested<'a>(node: Node<'a>, pending: &mut Vec<Node<'a>>, grammar: &Grammar) {
    let id = node.kind_id();
    if id == grammar.decorated_definition {
        if let Some(definition) = node.child_by_field_id(grammar.definition_field) {
            pending.push(definition);
        }
    } else if id == grammar.function_definition || id == grammar.class_definition || id == grammar.with_statement {
        push_block(pending, node.child_by_field_id(grammar.body_field));
    } else if id == grammar.case_clause {
        push_block(pending, node.child_by_field_id(grammar.consequence_field));
    } else if id == grammar.except_clause {
        push_block(pending, first_named_child(node, grammar.block));
    } else if id == grammar.if_statement || id == grammar.elif_clause {
        push_block(pending, node.child_by_field_id(grammar.consequence_field));
        push_alternatives(pending, node, grammar);
    } else if id == grammar.for_statement || id == grammar.while_statement {
        push_block(pending, node.child_by_field_id(grammar.body_field));
        push_alternatives(pending, node, grammar);
    } else if id == grammar.try_statement {
        push_try(node, pending, grammar);
    } else if id == grammar.match_statement {
        push_block(pending, node.child_by_field_id(grammar.body_field));
    }
}
