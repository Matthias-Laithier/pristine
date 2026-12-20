use tree_sitter::{Node, TreeCursor};

use crate::syntax::ParsedFile;
use crate::syntax::parsing::{function_name, line_of};

use super::super::structural::MINIMUM_STATEMENTS;
use super::{CloneRecord, StructuralRecord, digest};

pub fn extract_rust_clone_blocks(parsed: &ParsedFile) -> Vec<CloneRecord> {
    let mut clones = Vec::new();
    collect_rust_blocks(parsed, Some(&mut clones), None);
    clones
}

pub fn extract_rust_structural_blocks(parsed: &ParsedFile) -> Vec<StructuralRecord> {
    let mut structural = Vec::new();
    collect_rust_blocks(parsed, None, Some(&mut structural));
    structural
}

pub fn extract_rust_blocks(
    parsed: &ParsedFile,
    need_clones: bool,
    need_structural: bool,
) -> (Vec<CloneRecord>, Vec<StructuralRecord>) {
    let mut clones = Vec::new();
    let mut structural = Vec::new();
    collect_rust_blocks(
        parsed,
        need_clones.then_some(&mut clones),
        need_structural.then_some(&mut structural),
    );
    (clones, structural)
}

fn is_skipped_container(kind: &str) -> bool {
    matches!(
        kind,
        "use_declaration"
            | "struct_item"
            | "enum_item"
            | "union_item"
            | "type_item"
            | "macro_invocation"
            | "macro_definition"
            | "attribute_item"
            | "inner_attribute_item"
            | "line_comment"
            | "block_comment"
            | "doc_comment"
            | "string_literal"
            | "raw_string_literal"
            | "extern_crate_declaration"
            | "foreign_mod_item"
    )
}

fn advance_cursor(cursor: &mut TreeCursor<'_>) -> bool {
    loop {
        if cursor.goto_next_sibling() {
            return true;
        }
        if !cursor.goto_parent() {
            return false;
        }
    }
}

fn record_function(
    parsed: &ParsedFile,
    function: Node<'_>,
    clones: &mut Option<&mut Vec<CloneRecord>>,
    structural: &mut Option<&mut Vec<StructuralRecord>>,
) {
    let Some((body, statements)) = long_body(function) else {
        return;
    };
    let name = function_name(&parsed.text, function).to_string();
    let line = line_of(function);
    if let Some(out) = structural.as_deref_mut() {
        let (exact, shape) = digest::both_digests(function, body, &parsed.text, statements);
        if let Some(clone_out) = clones.as_deref_mut() {
            clone_out.push((name.clone(), line, exact.clone()));
        }
        if let Some(shape) = shape {
            out.push((name, line, shape, exact, statements as u32));
        }
    } else if let Some(clone_out) = clones.as_deref_mut() {
        let exact = digest::exact_digest(body, &parsed.text);
        clone_out.push((name, line, exact));
    }
}

fn visit_for_functions(
    parsed: &ParsedFile,
    node: Node<'_>,
    clones: &mut Option<&mut Vec<CloneRecord>>,
    structural: &mut Option<&mut Vec<StructuralRecord>>,
) -> bool {
    if node.child_count() == 0 {
        return false;
    }
    match node.kind() {
        "function_item" => {
            if crate::syntax::is_in_rust_test_scope(parsed, node) {
                return false;
            }
            record_function(parsed, node, clones, structural);
            node.child_by_field_name("body")
                .is_some_and(|body| parsed.node_text(body).contains("fn"))
        }
        "mod_item" => !crate::syntax::is_in_rust_test_scope(parsed, node) && parsed.node_text(node).contains("fn"),
        kind if is_skipped_container(kind) => false,
        _ => true,
    }
}

fn collect_rust_blocks(
    parsed: &ParsedFile,
    mut clones: Option<&mut Vec<CloneRecord>>,
    mut structural: Option<&mut Vec<StructuralRecord>>,
) {
    if parsed.is_test || !parsed.text.contains("fn") {
        return;
    }
    let mut cursor = parsed.tree.root_node().walk();
    loop {
        if visit_for_functions(parsed, cursor.node(), &mut clones, &mut structural) && cursor.goto_first_child() {
            continue;
        }
        if !advance_cursor(&mut cursor) {
            break;
        }
    }
}

fn long_body(function: Node<'_>) -> Option<(Node<'_>, usize)> {
    let body = function.child_by_field_name("body")?;
    if body.named_child_count() < MINIMUM_STATEMENTS {
        return None;
    }
    let mut cursor = body.walk();
    let statements = body
        .named_children(&mut cursor)
        .filter(|statement| !digest::is_ignored(statement.kind()))
        .count();
    (statements >= MINIMUM_STATEMENTS).then_some((body, statements))
}
