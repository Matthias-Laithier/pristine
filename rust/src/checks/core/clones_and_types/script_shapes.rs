//! JS/TS function-shape serialization for exact clone detection.
//!
//! Port of `function_clones/script_shapes.py`: a per-grammar table classifies
//! every node kind as fixed token, named leaf, or branch, then serializes a
//! statement block with raw bytes for leaves. Comments and optional semicolons
//! are ignored, so only syntax trees (identifiers and literal spelling
//! included) participate.

use std::sync::OnceLock;

use tree_sitter::{Language as TsLanguage, Node};

use crate::syntax::Language;
use crate::syntax::python_scopes::own_nodes;

pub const MINIMUM_STATEMENTS: usize = 6;
pub const SCRIPT_FUNCTIONS: &[&str] = &[
    "function_definition",
    "function_declaration",
    "generator_function_declaration",
    "method_definition",
    "lambda",
    "arrow_function",
    "function_expression",
    "generator_function",
];
pub const OWN_BOUNDARIES: &[&str] = &[
    "function_definition",
    "function_declaration",
    "generator_function_declaration",
    "method_definition",
    "lambda",
    "arrow_function",
    "function_expression",
    "class_declaration",
    "class",
];
pub const STATEMENTS: &[&str] = &["lexical_declaration", "variable_declaration"];
pub const IGNORED: &[&str] = &["comment", ";"];

const FIXED_NAMED: &[&str] = &["true", "false", "null", "this", "super"];
const PURE_NAMED_LEAVES: &[&str] = &[
    "identifier",
    "property_identifier",
    "number",
    "type_identifier",
    "shorthand_property_identifier",
    "shorthand_property_identifier_pattern",
    "string_fragment",
    "jsx_text",
    "private_property_identifier",
    "statement_identifier",
    "escape_sequence",
    "regex_pattern",
    "regex_flags",
];
const STATEMENT_CONTAINERS: &[&str] = &[
    "statement_block",
    "if_statement",
    "else_clause",
    "for_statement",
    "for_in_statement",
    "while_statement",
    "do_statement",
    "try_statement",
    "catch_clause",
    "finally_clause",
    "switch_statement",
    "switch_body",
    "switch_case",
    "switch_default",
    "with_statement",
    "labeled_statement",
    "export_statement",
    "namespace_declaration",
    "internal_module",
    "module",
];

pub struct ShapeTable {
    fixed: Vec<Option<Box<[u8]>>>,
    leaf: Vec<Option<Box<[u8]>>>,
    branch: Vec<Option<Box<[u8]>>>,
    is_stmt: Vec<bool>,
    is_container: Vec<bool>,
    stmt_block_id: i32,
    stmt_tag: Vec<u8>,
}

#[derive(Clone, Copy)]
enum TagRef {
    Statement,
    Fixed(usize),
    Leaf(usize),
    Branch(usize),
}

enum Step<'a> {
    Enter(Node<'a>, TagRef),
    Exit(Node<'a>, usize),
    Fixed(TagRef),
    Leaf(Node<'a>, TagRef),
}

fn len_tag(length: usize) -> [u8; 5] {
    let mut tag = [0u8; 5];
    tag[0] = b':';
    tag[1..].copy_from_slice(&(length as u32).to_be_bytes());
    tag
}

fn tag_prefix(kind: &str) -> Vec<u8> {
    let mut tag = Vec::with_capacity(kind.len() + 2);
    tag.push(b'(');
    tag.extend_from_slice(kind.as_bytes());
    tag.push(0);
    tag
}

fn is_fixed_unnamed(language: &TsLanguage, kind_id: u16, kind: &str) -> bool {
    !language.node_kind_is_named(kind_id)
        && language.node_kind_is_visible(kind_id)
        && !kind.starts_with('_')
        && !kind.contains(' ')
        && kind != "end"
}

fn classify(
    language: &TsLanguage,
    kind_id: u16,
    kind: &str,
) -> (Option<Box<[u8]>>, Option<Box<[u8]>>, Option<Box<[u8]>>) {
    if IGNORED.contains(&kind) {
        return (None, None, None);
    }
    let tag = tag_prefix(kind);
    if is_fixed_unnamed(language, kind_id, kind) || FIXED_NAMED.contains(&kind) {
        let mut fixed = tag;
        fixed.extend_from_slice(&len_tag(kind.len()));
        fixed.extend_from_slice(kind.as_bytes());
        fixed.push(b')');
        return (Some(fixed.into_boxed_slice()), None, None);
    }
    if PURE_NAMED_LEAVES.contains(&kind) {
        (None, Some(tag.into_boxed_slice()), None)
    } else {
        (None, None, Some(tag.into_boxed_slice()))
    }
}

fn build_table(language: Language) -> ShapeTable {
    let ts_language = language.ts_language();
    let count = ts_language.node_kind_count();
    let mut fixed: Vec<Option<Box<[u8]>>> = vec![None; count];
    let mut leaf: Vec<Option<Box<[u8]>>> = vec![None; count];
    let mut branch: Vec<Option<Box<[u8]>>> = vec![None; count];
    let mut is_stmt = vec![false; count];
    let mut is_container = vec![false; count];
    for kind_id in 0..count {
        let Some(kind) = ts_language.node_kind_for_id(kind_id as u16) else {
            continue;
        };
        is_stmt[kind_id] = kind.ends_with("_statement") || STATEMENTS.contains(&kind);
        is_container[kind_id] = STATEMENT_CONTAINERS.contains(&kind);
        let (fixed_tag, leaf_tag, branch_tag) = classify(&ts_language, kind_id as u16, kind);
        fixed[kind_id] = fixed_tag;
        leaf[kind_id] = leaf_tag;
        branch[kind_id] = branch_tag;
    }
    let found = ts_language.id_for_node_kind("statement_block", true);
    let stmt_block_id = if found == 0 { -1 } else { i32::from(found) };
    let stmt_tag = if stmt_block_id >= 0 {
        branch
            .get(stmt_block_id as usize)
            .and_then(|tag| tag.as_ref())
            .map(|tag| tag.to_vec())
            .unwrap_or_else(|| b"(statement_block\x00".to_vec())
    } else {
        b"(statement_block\x00".to_vec()
    };
    ShapeTable {
        fixed,
        leaf,
        branch,
        is_stmt,
        is_container,
        stmt_block_id,
        stmt_tag,
    }
}

fn table_lock(language: Language) -> &'static OnceLock<ShapeTable> {
    static PYTHON: OnceLock<ShapeTable> = OnceLock::new();
    static TYPESCRIPT: OnceLock<ShapeTable> = OnceLock::new();
    static TSX: OnceLock<ShapeTable> = OnceLock::new();
    static JAVASCRIPT: OnceLock<ShapeTable> = OnceLock::new();
    match language {
        Language::Python => &PYTHON,
        Language::TypeScript => &TYPESCRIPT,
        Language::Tsx => &TSX,
        Language::JavaScript => &JAVASCRIPT,
    }
}

pub fn table_for(language: Language) -> &'static ShapeTable {
    table_lock(language).get_or_init(|| build_table(language))
}

/// Every function-like node in document order, nested functions included.
pub fn collect_script_functions<'a>(root: Node<'a>) -> Vec<Node<'a>> {
    let mut found = Vec::new();
    let mut pending = vec![root];
    while let Some(node) = pending.pop() {
        if SCRIPT_FUNCTIONS.contains(&node.kind()) {
            found.push(node);
        }
        let mut cursor = node.walk();
        let children: Vec<Node<'a>> = node.named_children(&mut cursor).collect();
        for child in children.into_iter().rev() {
            pending.push(child);
        }
    }
    found
}

impl ShapeTable {
    fn tag(&self, reference: TagRef) -> &[u8] {
        match reference {
            TagRef::Statement => &self.stmt_tag,
            TagRef::Fixed(index) => self.fixed[index].as_deref().unwrap_or_default(),
            TagRef::Leaf(index) => self.leaf[index].as_deref().unwrap_or_default(),
            TagRef::Branch(index) => self.branch[index].as_deref().unwrap_or_default(),
        }
    }

    fn child_tag(&self, kind_id: usize) -> Option<TagRef> {
        if let Some(Some(_)) = self.fixed.get(kind_id) {
            return Some(TagRef::Fixed(kind_id));
        }
        if let Some(Some(_)) = self.leaf.get(kind_id) {
            return Some(TagRef::Leaf(kind_id));
        }
        if let Some(Some(_)) = self.branch.get(kind_id) {
            return Some(TagRef::Branch(kind_id));
        }
        None
    }
}

fn append_raw(out: &mut Vec<u8>, node: Node<'_>, content: &[u8]) {
    let length = node.end_byte().saturating_sub(node.start_byte());
    out.extend_from_slice(&len_tag(length));
    if let Some(slice) = content.get(node.byte_range()) {
        out.extend_from_slice(slice);
    }
}

/// `serialize_body`: the branch serializer with statement-block memoization
/// removed (memoization never changes the produced bytes).
pub fn serialize_body(body: Node<'_>, content: &[u8], table: &ShapeTable) -> Vec<u8> {
    let mut out: Vec<u8> = Vec::new();
    let mut stack: Vec<Step<'_>> = vec![Step::Enter(body, TagRef::Statement)];
    while let Some(step) = stack.pop() {
        match step {
            Step::Fixed(reference) => out.extend_from_slice(table.tag(reference)),
            Step::Leaf(node, reference) => {
                out.extend_from_slice(table.tag(reference));
                append_raw(&mut out, node, content);
                out.push(b')');
            }
            Step::Exit(node, mark) => {
                if out.len() == mark {
                    append_raw(&mut out, node, content);
                }
                out.push(b')');
            }
            Step::Enter(node, reference) => {
                if node.child_count() == 0 {
                    out.extend_from_slice(table.tag(reference));
                    append_raw(&mut out, node, content);
                    out.push(b')');
                    continue;
                }
                out.extend_from_slice(table.tag(reference));
                let mark = out.len();
                stack.push(Step::Exit(node, mark));
                for index in (0..node.child_count()).rev() {
                    let Some(child) = node.child(index) else {
                        continue;
                    };
                    match table.child_tag(child.kind_id() as usize) {
                        Some(TagRef::Fixed(_)) => stack.push(Step::Fixed(TagRef::Fixed(child.kind_id() as usize))),
                        Some(TagRef::Leaf(_)) => stack.push(Step::Leaf(child, TagRef::Leaf(child.kind_id() as usize))),
                        Some(TagRef::Branch(_)) => {
                            stack.push(Step::Enter(child, TagRef::Branch(child.kind_id() as usize)))
                        }
                        Some(TagRef::Statement) | None => {}
                    }
                }
            }
        }
    }
    out
}

pub fn long_script_body_full(body: Node<'_>) -> bool {
    let mut count = 0usize;
    for node in own_nodes(body, OWN_BOUNDARIES, None) {
        let kind = node.kind();
        if !kind.ends_with("_statement") && !STATEMENTS.contains(&kind) {
            continue;
        }
        count += 1;
        if count == MINIMUM_STATEMENTS {
            return true;
        }
    }
    false
}

pub fn long_with_table(body: Node<'_>, table: &ShapeTable) -> bool {
    let mut count = 0usize;
    let mut pending = vec![body];
    while let Some(node) = pending.pop() {
        let mut cursor = node.walk();
        let children: Vec<Node<'_>> = node.named_children(&mut cursor).collect();
        for child in children {
            let kind_id = child.kind_id() as usize;
            if table.is_stmt.get(kind_id).copied().unwrap_or(false) {
                count += 1;
            }
            if table.is_container.get(kind_id).copied().unwrap_or(false) {
                pending.push(child);
            }
        }
        if count >= MINIMUM_STATEMENTS {
            return true;
        }
    }
    false
}

/// Long-bodied functions of a file, in the order the functions were found.
pub fn long_script_bodies<'a>(
    functions: &[Node<'a>],
    table: &ShapeTable,
    full_count: bool,
) -> Vec<(Node<'a>, Node<'a>)> {
    functions
        .iter()
        .filter_map(|function| {
            let body = function.child_by_field_name("body")?;
            if i32::from(body.kind_id()) != table.stmt_block_id || body.named_child_count() == 0 {
                return None;
            }
            let is_long = if full_count {
                long_script_body_full(body)
            } else {
                long_with_table(body, table)
            };
            is_long.then_some((*function, body))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::syntax::parse_tree;

    fn parse_js(text: &str) -> tree_sitter::Tree {
        parse_tree(Language::TypeScript, text.as_bytes()).expect("typescript parse")
    }

    fn serialized(text: &str) -> Vec<u8> {
        let tree = parse_js(text);
        let table = table_for(Language::TypeScript);
        let functions = crate::syntax::named_subtree(tree.root_node())
            .into_iter()
            .filter(|node| node.kind() == "function_declaration")
            .collect::<Vec<_>>();
        let longs = long_script_bodies(&functions, table, false);
        serialize_body(longs[0].1, text.as_bytes(), table)
    }

    #[test]
    fn comments_and_optional_semicolons_are_ignored() {
        let plain = serialized(
            "function f(order) { const total = order.total; notify(order); save(order); audit(order); log(order); return total; }",
        );
        let noisy = serialized(
            "function f(order) { const total = order.total; // note\n notify(order);\n save(order);\n audit(order);\n log(order);\n return total; }\n",
        );
        assert_eq!(plain, noisy);
    }

    #[test]
    fn identifiers_and_literals_stay_significant() {
        let base = "function f(order) { const total = order.total; notify(order); save(order); audit(order); log(order); return total; }";
        let renamed = base.replace("total", "sum");
        let scaled = base.replace("total", "sum").replace("return sum;", "return 1;");
        assert_ne!(serialized(base), serialized(&renamed));
        assert_ne!(serialized(&renamed), serialized(&scaled));
    }

    #[test]
    fn statement_threshold_counts_nested_blocks() {
        let tree = parse_js(
            "function a(order) { if (order.open) { close(order); notify(order); } else { audit(order); } log(order); }",
        );
        let table = table_for(Language::TypeScript);
        let functions = crate::syntax::named_subtree(tree.root_node())
            .into_iter()
            .filter(|node| node.kind() == "function_declaration")
            .collect::<Vec<_>>();
        assert!(long_script_bodies(&functions, table, false).is_empty());
        let extended = parse_js(
            "function a(order) { if (order.open) { close(order); notify(order); } else { audit(order); } log(order); save(order); }",
        );
        let functions = crate::syntax::named_subtree(extended.root_node())
            .into_iter()
            .filter(|node| node.kind() == "function_declaration")
            .collect::<Vec<_>>();
        assert_eq!(long_script_bodies(&functions, table, false).len(), 1);
    }
}
