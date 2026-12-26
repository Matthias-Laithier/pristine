use tree_sitter::Language as TsLanguage;

mod build;
mod discover;
mod exact;
mod exact_cache;

pub(crate) use crate::syntax::for_each_named_child;
pub(super) use build::Complexity;
pub use build::{ChildTag, ShapeTable, table_for};
pub use discover::{Walk, long_script_functions, long_script_functions_in_tree, walk_named};
pub use exact::serialize_body_key;
#[cfg(test)]
pub(super) use exact::serialize_body_key_with_complexity;
pub(super) use exact::{append_raw, serialize_child_into};
pub use exact_cache::{content_fingerprint, exact_body_key, remember_exact_key};
pub const KIND_IGNORED: u32 = 1 << 0;
pub const KIND_JSX_ELEMENT: u32 = 1 << 1;
pub const KIND_FOR_LOOP: u32 = 1 << 2;
pub const KIND_FUNCTION: u32 = 1 << 3;
pub const KIND_CLASS: u32 = 1 << 4;
pub const KIND_SCOPE_STOP: u32 = 1 << 5;
pub const KIND_BLOCK: u32 = 1 << 6;
pub const KIND_IDENTIFIER: u32 = 1 << 7;
pub const KIND_COMMENT: u32 = 1 << 8;
pub const KIND_SHORTHAND: u32 = 1 << 9;
pub const KIND_SHORTHAND_PATTERN: u32 = 1 << 10;
pub const KIND_CATCH: u32 = 1 << 11;
pub const KIND_LEXICAL: u32 = 1 << 12;
pub const KIND_STATEMENT: u32 = 1 << 13;
pub const KIND_CONTAINER: u32 = 1 << 14;
pub const KIND_BOUNDARY: u32 = 1 << 15;
pub const KIND_CONTROL_FLOW: u32 = 1 << 16;
pub const KIND_VARIABLE_DECLARATION: u32 = 1 << 17;
pub const KIND_FOR_IN: u32 = 1 << 18;
pub const KIND_FUNCTION_DECLARATION: u32 = 1 << 19;
pub const KIND_CLASS_DECLARATION: u32 = 1 << 20;
pub const KIND_VARIABLE_DECLARATOR: u32 = 1 << 21;
pub const KIND_LEAF: u32 = 1 << 22;
pub const KIND_STMT_CONTAINER: u32 = 1 << 23;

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
pub const CONTROL_FLOW_KINDS: &[&str] = &[
    "if_statement",
    "for_statement",
    "for_in_statement",
    "while_statement",
    "do_statement",
    "try_statement",
    "switch_statement",
    "ternary_expression",
];
pub const IGNORED: &[&str] = &["comment", ";"];
pub const LEXICAL_DECLARATION: &str = "lexical_declaration";

const JSX_ELEMENT_KINDS: &[&str] = &["jsx_opening_element", "jsx_closing_element", "jsx_self_closing_element"];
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
const LOCAL_EXTRA_CONTAINERS: &[&str] = &["program", "ambient_declaration", "namespace_export", "ERROR"];

const EXACT_KINDS: &[(&str, u32)] = &[
    ("comment", KIND_COMMENT),
    ("identifier", KIND_IDENTIFIER),
    ("statement_block", KIND_BLOCK),
    ("class_declaration", KIND_CLASS | KIND_CLASS_DECLARATION),
    ("shorthand_property_identifier", KIND_SHORTHAND),
    ("shorthand_property_identifier_pattern", KIND_SHORTHAND_PATTERN),
    ("catch_clause", KIND_CATCH),
    (LEXICAL_DECLARATION, KIND_LEXICAL),
    ("variable_declaration", KIND_VARIABLE_DECLARATION),
    ("variable_declarator", KIND_VARIABLE_DECLARATOR),
    ("for_statement", KIND_FOR_LOOP),
    ("for_in_statement", KIND_FOR_IN | KIND_FOR_LOOP),
    ("function_declaration", KIND_FUNCTION_DECLARATION),
    ("generator_function_declaration", KIND_FUNCTION_DECLARATION),
];

const FLAG_LISTS: &[(&[&str], u32)] = &[
    (IGNORED, KIND_IGNORED),
    (SCRIPT_FUNCTIONS, KIND_FUNCTION),
    (OWN_BOUNDARIES, KIND_SCOPE_STOP),
    (STATEMENT_CONTAINERS, KIND_CONTAINER | KIND_STMT_CONTAINER),
    (LOCAL_EXTRA_CONTAINERS, KIND_STMT_CONTAINER),
    (OWN_BOUNDARIES, KIND_BOUNDARY),
    (CONTROL_FLOW_KINDS, KIND_CONTROL_FLOW),
    (JSX_ELEMENT_KINDS, KIND_JSX_ELEMENT),
];

pub fn kind_flags(kind: &str) -> u32 {
    let mut flags = 0;
    for (name, flag) in EXACT_KINDS {
        flags |= if *name == kind { *flag } else { 0 };
    }
    for (names, flag) in FLAG_LISTS {
        flags |= if names.contains(&kind) { *flag } else { 0 };
    }
    if kind.ends_with("_statement") || matches!(kind, "lexical_declaration" | "variable_declaration") {
        flags |= KIND_STATEMENT;
    }
    if kind == "class" {
        flags |= KIND_CLASS;
    }
    flags
}

pub fn classify(language: &TsLanguage, kind_id: u16, kind: &str) -> ChildTag {
    if IGNORED.contains(&kind) {
        return ChildTag::None;
    }
    let tag = tag_prefix(kind);
    let fixed_unnamed = !language.node_kind_is_named(kind_id)
        && language.node_kind_is_visible(kind_id)
        && !kind.starts_with('_')
        && !kind.contains(' ')
        && kind != "end";
    if fixed_unnamed || FIXED_NAMED.contains(&kind) {
        let mut fixed = tag;
        fixed.extend_from_slice(&len_tag(kind.len()));
        fixed.extend_from_slice(kind.as_bytes());
        fixed.push(b')');
        return ChildTag::Fixed(fixed.into_boxed_slice());
    }
    if PURE_NAMED_LEAVES.contains(&kind) {
        ChildTag::Leaf(tag.into_boxed_slice())
    } else {
        ChildTag::Branch(tag.into_boxed_slice())
    }
}

pub fn len_tag(length: usize) -> [u8; 5] {
    let mut tag = [0u8; 5];
    tag[0] = b':';
    tag[1..].copy_from_slice(&(length as u32).to_be_bytes());
    tag
}

pub fn tag_prefix(kind: &str) -> Vec<u8> {
    let mut tag = Vec::with_capacity(kind.len() + 2);
    tag.push(b'(');
    tag.extend_from_slice(kind.as_bytes());
    tag.push(0);
    tag
}
