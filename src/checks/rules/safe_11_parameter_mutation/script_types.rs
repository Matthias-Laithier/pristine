use rustc_hash::FxHashSet;
use tree_sitter::Node;

use crate::checks::core::values::has_keyword;
use crate::clients::script_calls::{BINDING_FIELDS, BOUND_IDENTIFIERS, PATTERN_CONTAINERS};
use crate::syntax::fields::{FieldIds, child_by_field_id, child_by_field_with_ids, field_ids};
use crate::syntax::{ParsedFile, named_children};

const COLLECTION_TYPES: &[(&str, &str)] = &[("Array", "array"), ("Map", "map"), ("Record", "object")];
pub(super) const ARRAY_METHODS: &[&str] = &[
    "push",
    "pop",
    "shift",
    "unshift",
    "splice",
    "sort",
    "reverse",
    "fill",
    "copyWithin",
];
pub(super) const MAP_METHODS: &[&str] = &["set", "delete", "clear"];
pub(super) const SCAN_KINDS: &[&str] = &[
    "assignment_expression",
    "augmented_assignment_expression",
    "update_expression",
    "unary_expression",
    "call_expression",
    "variable_declarator",
    "for_in_statement",
    "catch_clause",
];
const DECLARATION_KINDS: &[&str] = &[
    "variable_declarator",
    "function_declaration",
    "class_declaration",
    "enum_declaration",
    "abstract_class_declaration",
    "type_alias_declaration",
    "interface_declaration",
    "type_parameter",
    "required_parameter",
    "optional_parameter",
    "import_specifier",
    "import_clause",
    "namespace_import",
];

fn is_collection_name(name: &str) -> bool {
    COLLECTION_TYPES.iter().any(|(builtin, _)| *builtin == name)
}

pub(super) fn collection_kind(parsed: &ParsedFile, node: Node<'_>, shadowed: &FxHashSet<&str>) -> Option<&'static str> {
    let kind = node.kind();
    if matches!(kind, "type_annotation" | "parenthesized_type") && node.named_child_count() == 1 {
        return collection_kind(parsed, node.named_child(0)?, shadowed);
    }
    if kind == "union_type" {
        return union_member(parsed, node, shadowed);
    }
    match kind {
        "array_type" | "tuple_type" => Some("array"),
        "object_type" => Some("object"),
        "generic_type" => generic_kind(parsed, node, shadowed),
        _ => None,
    }
}

fn generic_kind(parsed: &ParsedFile, node: Node<'_>, shadowed: &FxHashSet<&str>) -> Option<&'static str> {
    let name = parsed
        .text_of(child_by_field_id(node, field_ids(parsed.language).name))
        .unwrap_or("");
    COLLECTION_TYPES
        .iter()
        .find(|(builtin, _)| *builtin == name)
        .filter(|_| !shadowed.contains(name))
        .map(|(_, collection)| *collection)
}

fn union_member(parsed: &ParsedFile, node: Node<'_>, shadowed: &FxHashSet<&str>) -> Option<&'static str> {
    let mut members = named_children(node)
        .into_iter()
        .filter(|child| !matches!(parsed.node_text(*child), "null" | "undefined"));
    let member = members.next()?;
    members
        .next()
        .is_none()
        .then(|| collection_kind(parsed, member, shadowed))
        .flatten()
}

fn insert_collection<'a>(parsed: &'a ParsedFile, node: Node<'a>, out: &mut FxHashSet<&'a str>) {
    let name = parsed.node_text(node);
    if is_collection_name(name) {
        out.insert(name);
    }
}

fn collect_pattern_collections<'a>(
    parsed: &'a ParsedFile,
    pattern: Node<'a>,
    fields: &FieldIds,
    out: &mut FxHashSet<&'a str>,
) {
    let kind = parsed.kind_of(pattern);
    if BOUND_IDENTIFIERS.contains(&kind) {
        insert_collection(parsed, pattern, out);
        return;
    }
    if let Some((_, field)) = BINDING_FIELDS.iter().find(|(entry, _)| *entry == kind)
        && let Some(child) = child_by_field_with_ids(pattern, fields, field)
    {
        collect_pattern_collections(parsed, child, fields, out);
        return;
    }
    if !PATTERN_CONTAINERS.contains(&kind) {
        return;
    }
    let mut cursor = pattern.walk();
    for child in pattern.named_children(&mut cursor) {
        collect_pattern_collections(parsed, child, fields, out);
    }
}

fn collect_import_clause_names<'a>(parsed: &'a ParsedFile, node: Node<'a>, out: &mut FxHashSet<&'a str>) {
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        if parsed.kind_of(child) == "identifier" {
            insert_collection(parsed, child, out);
        }
    }
}

fn collect_declaration_names<'a>(
    parsed: &'a ParsedFile,
    node: Node<'a>,
    fields: &FieldIds,
    out: &mut FxHashSet<&'a str>,
) {
    let kind = parsed.kind_of(node);
    if matches!(kind, "import_clause" | "namespace_import") {
        collect_import_clause_names(parsed, node, out);
        return;
    }
    let mut target = child_by_field_with_ids(node, fields, declaration_field(kind));
    if kind == "import_specifier" && target.is_none() {
        target = child_by_field_id(node, fields.name);
    }
    if let Some(target) = target {
        collect_pattern_collections(parsed, target, fields, out);
    }
}

fn declaration_field(kind: &str) -> &'static str {
    match kind {
        "required_parameter" | "optional_parameter" => "pattern",
        "import_specifier" => "alias",
        "variable_declarator" | "function_declaration" | "class_declaration" | "enum_declaration" => "name",
        "abstract_class_declaration" | "type_alias_declaration" | "interface_declaration" | "type_parameter" => "name",
        _ => "",
    }
}

pub(super) fn shadowed_collections(parsed: &ParsedFile) -> FxHashSet<&str> {
    if !COLLECTION_TYPES.iter().any(|(name, _)| has_keyword(&parsed.text, name)) {
        return FxHashSet::default();
    }
    let fields = field_ids(parsed.language);
    let mut shadowed = FxHashSet::default();
    for node in parsed.nodes_of(DECLARATION_KINDS) {
        collect_declaration_names(parsed, node, fields, &mut shadowed);
    }
    shadowed
}
