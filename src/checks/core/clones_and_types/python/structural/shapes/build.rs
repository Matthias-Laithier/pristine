use crate::syntax::Language;
use crate::syntax::kinds::is_guaranteed_leaf;

use super::{
    FLAG_AS_PATTERN_TARGET, FLAG_BINDING_GROUP, FLAG_CASE_PATTERN, FLAG_DICT_PATTERN, FLAG_IF_CLAUSE,
    FLAG_KEYWORD_PATTERN, FLAG_PATTERN_GROUP, FLAG_VALUE_PATTERN, PyFields, PyShapeTable, PyTag,
};

const BINDING_GROUPS: &[&str] = &[
    "pattern_list",
    "tuple_pattern",
    "list_pattern",
    "tuple",
    "list",
    "list_splat_pattern",
    "splat_pattern",
];
const PATTERN_GROUPS: &[&str] = &[
    "case_pattern",
    "class_pattern",
    "union_pattern",
    "list_pattern",
    "tuple_pattern",
    "splat_pattern",
    "complex_pattern",
];
const VALUE_PATTERNS: &[&str] = &[
    "dotted_name",
    "attribute",
    "string",
    "integer",
    "float",
    "true",
    "false",
    "none",
];

fn tag_for_leaf(kind: &str) -> PyTag {
    match kind {
        "comment" => PyTag::Comment,
        "identifier" => PyTag::Identifier,
        "attribute" => PyTag::Attribute,
        "keyword_argument" => PyTag::KeywordArgument,
        "string" => PyTag::String,
        "global_statement" | "nonlocal_statement" => PyTag::ScopeStatement,
        "named_expression" => PyTag::NamedExpression,
        "dotted_name" | "aliased_import" | "relative_import" | "wildcard_import" => PyTag::RawName,
        _ => PyTag::Generic,
    }
}

fn tag_for_compound(kind: &str) -> PyTag {
    match kind {
        "function_definition" => PyTag::Function,
        "class_definition" => PyTag::Class,
        "decorated_definition" => PyTag::Decorated,
        "lambda" => PyTag::Lambda,
        "assignment" => PyTag::Assignment,
        "augmented_assignment" => PyTag::AugmentedAssignment,
        "as_pattern" => PyTag::AsPattern,
        "case_clause" => PyTag::CaseClause,
        "list_comprehension" | "set_comprehension" | "dictionary_comprehension" | "generator_expression" => {
            PyTag::Comprehension
        }
        "yield" => PyTag::Yield,
        "for_statement" => PyTag::ForStatement,
        "with_statement" => PyTag::WithStatement,
        "for_in_clause" => PyTag::ForInClause,
        "except_clause" => PyTag::ExceptClause,
        _ => PyTag::Generic,
    }
}

fn tag_for_kind(kind: &str, named: bool) -> PyTag {
    if !named {
        return if kind == ";" { PyTag::Semicolon } else { PyTag::Generic };
    }
    let leaf = tag_for_leaf(kind);
    if leaf != PyTag::Generic {
        leaf
    } else {
        tag_for_compound(kind)
    }
}

fn flags_for_kind(kind: &str, named: bool) -> u8 {
    if !named {
        return 0;
    }
    let mut bits = 0u8;
    if BINDING_GROUPS.contains(&kind) {
        bits |= FLAG_BINDING_GROUP;
    }
    if PATTERN_GROUPS.contains(&kind) {
        bits |= FLAG_PATTERN_GROUP;
    }
    if VALUE_PATTERNS.contains(&kind) {
        bits |= FLAG_VALUE_PATTERN;
    }
    bits | extra_flag(kind)
}

fn extra_flag(kind: &str) -> u8 {
    match kind {
        "case_pattern" => FLAG_CASE_PATTERN,
        "as_pattern_target" => FLAG_AS_PATTERN_TARGET,
        "keyword_pattern" => FLAG_KEYWORD_PATTERN,
        "dict_pattern" => FLAG_DICT_PATTERN,
        "if_clause" => FLAG_IF_CLAUSE,
        _ => 0,
    }
}

fn build_fields(ts: &tree_sitter::Language) -> PyFields {
    PyFields {
        name: ts.field_id_for_name("name"),
        value: ts.field_id_for_name("value"),
        left: ts.field_id_for_name("left"),
        right: ts.field_id_for_name("right"),
        object: ts.field_id_for_name("object"),
        attribute: ts.field_id_for_name("attribute"),
        body: ts.field_id_for_name("body"),
        parameters: ts.field_id_for_name("parameters"),
        alias: ts.field_id_for_name("alias"),
        definition: ts.field_id_for_name("definition"),
        type_field: ts.field_id_for_name("type"),
        operator: ts.field_id_for_name("operator"),
        key: ts.field_id_for_name("key"),
        return_type: ts.field_id_for_name("return_type"),
        superclasses: ts.field_id_for_name("superclasses"),
    }
}

pub(super) fn build_table() -> PyShapeTable {
    let ts = Language::Python.ts_language();
    let count = ts.node_kind_count();
    let mut names = Vec::with_capacity(count);
    let mut tags = Vec::with_capacity(count);
    let mut flags = Vec::with_capacity(count);
    let mut is_leaf = Vec::with_capacity(count);
    for raw in 0..count {
        let id = raw as u16;
        let name = ts.node_kind_for_id(id).unwrap_or("");
        let named = ts.node_kind_is_named(id);
        names.push(name.to_owned());
        tags.push(tag_for_kind(name, named));
        flags.push(flags_for_kind(name, named));
        is_leaf.push(is_guaranteed_leaf(Language::Python, id));
    }
    PyShapeTable {
        names: names.into_boxed_slice(),
        tags: tags.into_boxed_slice(),
        flags: flags.into_boxed_slice(),
        is_leaf: is_leaf.into_boxed_slice(),
        async_token: ts.id_for_node_kind("async", false),
        from_token: ts.id_for_node_kind("from", false),
        fields: build_fields(&ts),
    }
}
