use std::num::NonZeroU16;

use rustc_hash::FxHashSet;
use tree_sitter::{Node, TreeCursor};

use crate::syntax::fields::child_by_field_id;

use super::super::super::structural::{MINIMUM_FLAT_STATEMENTS, MINIMUM_STATEMENTS};
use super::super::node_str;
use super::super::shapes::{
    KIND_BOUNDARY, KIND_CATCH, KIND_CLASS_DECLARATION, KIND_CONTROL_FLOW, KIND_FOR_IN, KIND_FUNCTION_DECLARATION,
    KIND_IDENTIFIER, KIND_LEXICAL, KIND_SCOPE_STOP, KIND_STATEMENT, KIND_STMT_CONTAINER, KIND_VARIABLE_DECLARATION,
    KIND_VARIABLE_DECLARATOR, ShapeTable, Walk, for_each_named_child, walk_named,
};

const DECL_FLAGS: u32 =
    KIND_LEXICAL | KIND_VARIABLE_DECLARATION | KIND_FOR_IN | KIND_CLASS_DECLARATION | KIND_FUNCTION_DECLARATION;

pub fn collect_function_locals<'a>(text: &'a str, body: Node<'_>, table: &ShapeTable) -> FxHashSet<&'a str> {
    let mut scan = LocalScan {
        text,
        table,
        block_id: body.kind_id(),
        found: FxHashSet::default(),
    };
    scan.walk(&mut body.walk(), false);
    scan.found
}

struct LocalScan<'a, 't> {
    text: &'a str,
    table: &'t ShapeTable,
    block_id: u16,
    found: FxHashSet<&'a str>,
}

impl LocalScan<'_, '_> {
    fn walk(&mut self, cursor: &mut TreeCursor<'_>, nested: bool) {
        let node = cursor.node();
        if !node.is_named() || !self.visit(node, nested) {
            return;
        }
        let child_nested = node.kind_id() == self.block_id && cursor.depth() > 0;
        if cursor.goto_first_child() {
            self.walk(cursor, child_nested);
            while cursor.goto_next_sibling() {
                self.walk(cursor, child_nested);
            }
            cursor.goto_parent();
        }
    }

    fn visit(&mut self, node: Node<'_>, nested: bool) -> bool {
        let flags = self.table.flags(node.kind_id());
        if flags & KIND_LEXICAL != 0 && nested {
            return false;
        }
        if flags & DECL_FLAGS != 0 {
            collect_decl(self.text, node, self.table, false, &mut self.found);
        }
        flags & (KIND_SCOPE_STOP | KIND_CATCH) == 0 && (flags & KIND_STMT_CONTAINER != 0 || node.is_error())
    }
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

pub fn collect_block_lexical_locals<'a>(text: &'a str, block: Node<'_>, table: &ShapeTable) -> FxHashSet<&'a str> {
    let mut found = FxHashSet::default();
    for_each_named_child(block, |child| {
        let flags = table.flags(child.kind_id());
        if flags & (KIND_LEXICAL | KIND_CLASS_DECLARATION) != 0 {
            collect_decl(text, child, table, true, &mut found);
        }
    });
    found
}

pub fn collect_for_loop_locals<'a>(text: &'a str, node: Node<'_>, table: &ShapeTable) -> FxHashSet<&'a str> {
    let mut found = FxHashSet::default();
    if table.flags(node.kind_id()) & KIND_FOR_IN != 0 {
        collect_decl(text, node, table, true, &mut found);
    }
    found
}

fn collect_declarators<'a>(text: &'a str, declaration: Node<'_>, table: &ShapeTable, out: &mut FxHashSet<&'a str>) {
    for_each_named_child(declaration, |child| {
        if table.flags(child.kind_id()) & KIND_VARIABLE_DECLARATOR != 0 {
            collect_pattern(text, child_by_field_id(child, table.field_name), table, out);
        }
    });
}

fn collect_decl<'a>(text: &'a str, node: Node<'_>, table: &ShapeTable, lex: bool, out: &mut FxHashSet<&'a str>) {
    let flags = table.flags(node.kind_id());
    if flags & KIND_LEXICAL != 0 || (!lex && flags & KIND_VARIABLE_DECLARATION != 0) {
        collect_declarators(text, node, table, out);
        return;
    }
    if flags & KIND_FOR_IN != 0 {
        let lexical =
            child_by_field_id(node, table.field_kind).is_some_and(|kind| !lex || node_str(text, kind) != "var");
        if lexical {
            collect_pattern(text, child_by_field_id(node, table.field_left), table, out);
        }
        return;
    }
    if flags & KIND_CLASS_DECLARATION != 0 || (!lex && flags & KIND_FUNCTION_DECLARATION != 0) {
        collect_declared_identifier(text, node, table, out);
    }
}

fn collect_declared_identifier<'a>(text: &'a str, node: Node<'_>, table: &ShapeTable, out: &mut FxHashSet<&'a str>) {
    if let Some(name) =
        child_by_field_id(node, table.field_name).filter(|name| table.flags(name.kind_id()) & KIND_IDENTIFIER != 0)
    {
        out.insert(node_str(text, name));
    }
}

pub fn collect_pattern_names<'a>(text: &'a str, node: Option<Node<'_>>, table: &ShapeTable) -> FxHashSet<&'a str> {
    let mut out = FxHashSet::default();
    collect_pattern(text, node, table, &mut out);
    out
}

fn pattern_child_field(kind: &str, table: &ShapeTable) -> Option<Option<NonZeroU16>> {
    match kind {
        "required_parameter" | "optional_parameter" => Some(table.field_pattern),
        "assignment_pattern" | "object_assignment_pattern" => Some(table.field_left),
        "pair_pattern" => Some(table.field_value),
        _ => None,
    }
}

fn collect_pattern<'a>(text: &'a str, node: Option<Node<'_>>, table: &ShapeTable, out: &mut FxHashSet<&'a str>) {
    let Some(node) = node else {
        return;
    };
    let kind = table.kind_name(node.kind_id());
    if let Some(field) = pattern_child_field(kind, table) {
        return collect_pattern(text, child_by_field_id(node, field), table, out);
    }
    collect_pattern_item(text, node, kind, table, out);
}

fn collect_pattern_item<'a>(
    text: &'a str,
    node: Node<'_>,
    kind: &str,
    table: &ShapeTable,
    out: &mut FxHashSet<&'a str>,
) {
    match kind {
        "identifier" => {
            let ident = node_str(text, node);
            if ident != "this" {
                out.insert(ident);
            }
        }
        "shorthand_property_identifier_pattern" => {
            out.insert(node_str(text, node));
        }
        "object_pattern" | "array_pattern" => {
            for_each_named_child(node, |child| collect_pattern(text, Some(child), table, out));
        }
        "rest_pattern" if node.named_child_count() > 0 => {
            collect_pattern(text, node.named_child(0), table, out);
        }
        _ => {}
    }
}

#[cfg(test)]
#[path = "locals_tests.rs"]
mod tests;
