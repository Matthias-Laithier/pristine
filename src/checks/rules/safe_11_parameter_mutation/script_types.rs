use rustc_hash::FxHashSet;
use tree_sitter::Node;

use crate::clients::script_calls::{BINDING_FIELDS, BOUND_IDENTIFIERS, PATTERN_CONTAINERS};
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

fn is_ident_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'$'
}

fn has_keyword(text: &str, keyword: &str) -> bool {
    let bytes = text.as_bytes();
    let len = keyword.len();
    text.match_indices(keyword).any(|(start, _)| {
        let before_ok = start == 0 || !is_ident_byte(bytes[start - 1]);
        let end = start + len;
        let after_ok = end == bytes.len() || !is_ident_byte(bytes[end]);
        before_ok && after_ok
    })
}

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
    let name = parsed.text_of(node.child_by_field_name("name")).unwrap_or("");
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

fn collect_pattern_collections<'a>(parsed: &'a ParsedFile, pattern: Node<'a>, out: &mut FxHashSet<&'a str>) {
    let kind = pattern.kind();
    if BOUND_IDENTIFIERS.contains(&kind) {
        insert_collection(parsed, pattern, out);
        return;
    }
    if let Some((_, field)) = BINDING_FIELDS.iter().find(|(entry, _)| *entry == kind)
        && let Some(child) = pattern.child_by_field_name(field)
    {
        collect_pattern_collections(parsed, child, out);
        return;
    }
    if !PATTERN_CONTAINERS.contains(&kind) {
        return;
    }
    let mut cursor = pattern.walk();
    for child in pattern.named_children(&mut cursor) {
        collect_pattern_collections(parsed, child, out);
    }
}

fn collect_import_clause_names<'a>(parsed: &'a ParsedFile, node: Node<'a>, out: &mut FxHashSet<&'a str>) {
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        if child.kind() == "identifier" {
            insert_collection(parsed, child, out);
        }
    }
}

fn collect_declaration_names<'a>(parsed: &'a ParsedFile, node: Node<'a>, out: &mut FxHashSet<&'a str>) {
    if matches!(node.kind(), "import_clause" | "namespace_import") {
        collect_import_clause_names(parsed, node, out);
        return;
    }
    let mut target = node.child_by_field_name(declaration_field(node.kind()));
    if node.kind() == "import_specifier" && target.is_none() {
        target = node.child_by_field_name("name");
    }
    if let Some(target) = target {
        collect_pattern_collections(parsed, target, out);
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
    let mut shadowed = FxHashSet::default();
    for node in parsed.nodes_of(DECLARATION_KINDS) {
        collect_declaration_names(parsed, node, &mut shadowed);
    }
    shadowed
}
