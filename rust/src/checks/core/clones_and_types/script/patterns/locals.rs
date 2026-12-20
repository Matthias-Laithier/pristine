use rustc_hash::FxHashSet;
use tree_sitter::Node;

use super::super::super::structural::{MINIMUM_FLAT_STATEMENTS, MINIMUM_STATEMENTS};
use super::super::node_str;
use super::super::shapes::{
    KIND_BOUNDARY, KIND_CATCH, KIND_CLASS_DECLARATION, KIND_CONTROL_FLOW, KIND_FOR_IN, KIND_FUNCTION_DECLARATION,
    KIND_IDENTIFIER, KIND_LEXICAL, KIND_SCOPE_STOP, KIND_STATEMENT, KIND_VARIABLE_DECLARATION,
    KIND_VARIABLE_DECLARATOR, ShapeTable, Walk, for_each_named_child, walk_named,
};
use super::collect_pattern_names_into;

const DECL_FLAGS: u32 =
    KIND_LEXICAL | KIND_VARIABLE_DECLARATION | KIND_FOR_IN | KIND_CLASS_DECLARATION | KIND_FUNCTION_DECLARATION;

fn is_nested_lexical(node: Node<'_>, flags: u32, block_id: i32, body_id: usize) -> bool {
    flags & KIND_LEXICAL != 0
        && node
            .parent()
            .is_some_and(|parent| i32::from(parent.kind_id()) == block_id && parent.id() != body_id)
}

pub fn collect_function_locals<'a>(content: &'a [u8], body: Node<'_>, table: &ShapeTable) -> FxHashSet<&'a str> {
    let mut found = FxHashSet::default();
    let block_id = i32::from(body.kind_id());
    let body_id = body.id();
    walk_named(body, |node| {
        let flags = table.flags(node.kind_id());
        if is_nested_lexical(node, flags, block_id, body_id) {
            return Walk::Skip;
        }
        if flags & DECL_FLAGS != 0 {
            collect_decl_names(content, node, table, false, &mut found);
        }
        if flags & (KIND_SCOPE_STOP | KIND_CATCH) != 0 {
            return Walk::Skip;
        }
        Walk::Descend
    });
    found
}

pub fn qualifies_script_complexity(body: Node<'_>, table: &ShapeTable) -> bool {
    let mut count = 0usize;
    let mut has_branch = false;
    let mut qualified = false;
    walk_named(body, |node| {
        let flags = table.flags(node.kind_id());
        if flags & KIND_STATEMENT != 0 {
            count += 1;
        }
        if flags & KIND_CONTROL_FLOW != 0 {
            has_branch = true;
        }
        if (has_branch && count >= MINIMUM_STATEMENTS) || count >= MINIMUM_FLAT_STATEMENTS {
            qualified = true;
            return Walk::Stop;
        }
        if flags & KIND_BOUNDARY != 0 {
            Walk::Skip
        } else {
            Walk::Descend
        }
    });
    qualified
}

pub fn collect_block_lexical_locals<'a>(content: &'a [u8], block: Node<'_>, table: &ShapeTable) -> FxHashSet<&'a str> {
    let mut found = FxHashSet::default();
    for_each_named_child(block, |child| {
        let flags = table.flags(child.kind_id());
        if flags & (KIND_LEXICAL | KIND_CLASS_DECLARATION) != 0 {
            collect_decl_names(content, child, table, true, &mut found);
        }
    });
    found
}

pub fn collect_for_loop_locals<'a>(content: &'a [u8], node: Node<'_>, table: &ShapeTable) -> FxHashSet<&'a str> {
    let mut found = FxHashSet::default();
    if table.flags(node.kind_id()) & KIND_FOR_IN != 0 {
        collect_decl_names(content, node, table, true, &mut found);
    }
    found
}

fn collect_declarator_names<'a>(
    content: &'a [u8],
    declaration: Node<'_>,
    table: &ShapeTable,
    out: &mut FxHashSet<&'a str>,
) {
    for_each_named_child(declaration, |child| {
        if table.flags(child.kind_id()) & KIND_VARIABLE_DECLARATOR != 0 {
            collect_pattern_names_into(content, child.child_by_field_name("name"), out);
        }
    });
}

fn collect_decl_names<'a>(
    content: &'a [u8],
    node: Node<'_>,
    table: &ShapeTable,
    lexical_only: bool,
    out: &mut FxHashSet<&'a str>,
) {
    let flags = table.flags(node.kind_id());
    if flags & KIND_LEXICAL != 0 || (!lexical_only && flags & KIND_VARIABLE_DECLARATION != 0) {
        collect_declarator_names(content, node, table, out);
        return;
    }
    if flags & KIND_FOR_IN != 0 {
        let lexical = node
            .child_by_field_name("kind")
            .is_some_and(|kind| !lexical_only || node_str(content, kind) != "var");
        if lexical {
            collect_pattern_names_into(content, node.child_by_field_name("left"), out);
        }
        return;
    }
    if flags & KIND_CLASS_DECLARATION != 0 || (!lexical_only && flags & KIND_FUNCTION_DECLARATION != 0) {
        collect_declared_identifier(content, node, table, out);
    }
}

fn collect_declared_identifier<'a>(
    content: &'a [u8],
    node: Node<'_>,
    table: &ShapeTable,
    out: &mut FxHashSet<&'a str>,
) {
    if let Some(name) = node
        .child_by_field_name("name")
        .filter(|name| table.flags(name.kind_id()) & KIND_IDENTIFIER != 0)
    {
        out.insert(node_str(content, name));
    }
}
