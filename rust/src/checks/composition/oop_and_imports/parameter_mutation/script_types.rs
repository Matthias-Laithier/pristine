use rustc_hash::FxHashSet;
use tree_sitter::Node;

use crate::clients::script_calls::bound_names;
use crate::syntax::{ParsedFile, named_children};

const COLLECTION_TYPES: &[(&str, &str)] = &[("Array", "array"), ("Map", "map"), ("Record", "object")];
const DECLARATION_TEXT: &str = "variable_declarator function_declaration class_declaration enum_declaration abstract_class_declaration type_alias_declaration interface_declaration type_parameter required_parameter optional_parameter import_specifier";

pub(super) fn collection_kind(
    parsed: &ParsedFile,
    node: Node<'_>,
    shadowed: &FxHashSet<String>,
) -> Option<&'static str> {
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

fn generic_kind(parsed: &ParsedFile, node: Node<'_>, shadowed: &FxHashSet<String>) -> Option<&'static str> {
    let name = parsed.text_of(node.child_by_field_name("name")).unwrap_or("");
    COLLECTION_TYPES
        .iter()
        .find(|(builtin, _)| *builtin == name)
        .filter(|_| !shadowed.contains(name))
        .map(|(_, collection)| *collection)
}

fn union_member(parsed: &ParsedFile, node: Node<'_>, shadowed: &FxHashSet<String>) -> Option<&'static str> {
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

fn declaration_names(parsed: &ParsedFile, node: Node<'_>) -> FxHashSet<String> {
    if matches!(node.kind(), "import_clause" | "namespace_import") {
        return named_children(node)
            .into_iter()
            .filter(|child| child.kind() == "identifier")
            .map(|child| parsed.node_text(child).to_string())
            .collect();
    }
    let mut target = node.child_by_field_name(declaration_field(node.kind()));
    if node.kind() == "import_specifier" && target.is_none() {
        target = node.child_by_field_name("name");
    }
    bound_names(parsed, target)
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

pub(super) fn shadowed_collections(parsed: &ParsedFile) -> FxHashSet<String> {
    if !COLLECTION_TYPES.iter().any(|(name, _)| parsed.text.contains(name)) {
        return FxHashSet::default();
    }
    let kinds: Vec<&str> = DECLARATION_TEXT.split_whitespace().collect();
    parsed
        .nodes_of(&kinds)
        .into_iter()
        .chain(parsed.nodes_of(&["import_clause", "namespace_import"]))
        .flat_map(|node| declaration_names(parsed, node))
        .filter(|name| COLLECTION_TYPES.iter().any(|(builtin, _)| builtin == name))
        .collect()
}
