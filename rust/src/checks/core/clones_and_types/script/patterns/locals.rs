use rustc_hash::FxHashSet;
use tree_sitter::Node;

use super::super::super::structural::{MINIMUM_FLAT_STATEMENTS, MINIMUM_STATEMENTS};
use super::super::node_str;
use super::super::shapes::{
    KIND_BOUNDARY, KIND_CATCH, KIND_CLASS_DECLARATION, KIND_CONTROL_FLOW, KIND_FOR_IN, KIND_FUNCTION_DECLARATION,
    KIND_IDENTIFIER, KIND_LEXICAL, KIND_SCOPE_STOP, KIND_STATEMENT, KIND_VARIABLE_DECLARATION,
    KIND_VARIABLE_DECLARATOR, ShapeTable, Walk, for_each_named_child, walk_named,
};
use super::collect_pattern_names;

pub fn collect_function_locals<'a>(content: &'a [u8], body: Node<'_>, table: &ShapeTable) -> FxHashSet<&'a str> {
    let mut found = FxHashSet::default();
    let block_id = i32::from(body.kind_id());
    walk_named(body, |node| {
        let flags = table.flags(node.kind_id());
        let nested = node
            .parent()
            .is_some_and(|parent| i32::from(parent.kind_id()) == block_id && parent.id() != body.id());
        if flags & KIND_LEXICAL != 0 && nested {
            return Walk::Skip;
        }
        found.extend(decl_names(content, node, table, false));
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
            found.extend(decl_names(content, child, table, true));
        }
    });
    found
}

pub fn collect_for_loop_locals<'a>(content: &'a [u8], node: Node<'_>, table: &ShapeTable) -> FxHashSet<&'a str> {
    if table.flags(node.kind_id()) & KIND_FOR_IN != 0 {
        return decl_names(content, node, table, true);
    }
    FxHashSet::default()
}

fn declarator_names<'a>(content: &'a [u8], declaration: Node<'_>, table: &ShapeTable) -> FxHashSet<&'a str> {
    let mut names = FxHashSet::default();
    for_each_named_child(declaration, |child| {
        if table.flags(child.kind_id()) & KIND_VARIABLE_DECLARATOR != 0 {
            names.extend(collect_pattern_names(content, child.child_by_field_name("name")));
        }
    });
    names
}

fn decl_names<'a>(content: &'a [u8], node: Node<'_>, table: &ShapeTable, lexical_only: bool) -> FxHashSet<&'a str> {
    let flags = table.flags(node.kind_id());
    if flags & KIND_LEXICAL != 0 || (!lexical_only && flags & KIND_VARIABLE_DECLARATION != 0) {
        return declarator_names(content, node, table);
    }
    if flags & KIND_FOR_IN != 0 {
        let lexical = node
            .child_by_field_name("kind")
            .is_some_and(|kind| !lexical_only || node_str(content, kind) != "var");
        return if lexical {
            collect_pattern_names(content, node.child_by_field_name("left"))
        } else {
            FxHashSet::default()
        };
    }
    if flags & KIND_CLASS_DECLARATION != 0 || (!lexical_only && flags & KIND_FUNCTION_DECLARATION != 0) {
        return declared_identifier(content, node, table);
    }
    FxHashSet::default()
}

fn declared_identifier<'a>(content: &'a [u8], node: Node<'_>, table: &ShapeTable) -> FxHashSet<&'a str> {
    let mut names = FxHashSet::default();
    if let Some(name) = node
        .child_by_field_name("name")
        .filter(|name| table.flags(name.kind_id()) & KIND_IDENTIFIER != 0)
    {
        names.insert(node_str(content, name));
    }
    names
}
