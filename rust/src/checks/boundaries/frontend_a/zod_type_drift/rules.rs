use super::{
    KEY_PRESERVING_METHODS, MIN_EXACT_MATCH_KEYS, MIN_STEM_SHARED_KEYS, NON_DATA_MEMBER_KINDS, Names, Node,
    PROPS_SUFFIX, ParsedFile, ZOD_COUPLED_MARKERS, ZOD_DERIVED_MARKERS, callee_text, literal_key, named_children,
    normalize_stem, text_of, unwrap_parens,
};
pub(super) struct ZodSchema<'a> {
    pub(super) name: &'a str,
    stem: String,
    keys: Names<'a>,
    has_spread: bool,
}

fn object_literal_keys<'a>(parsed: &'a ParsedFile, object: Node<'_>) -> (Names<'a>, bool) {
    let mut keys = Names::default();
    let mut has_spread = false;
    for child in named_children(object) {
        let key = match child.kind() {
            "pair" => literal_key(parsed, child.child_by_field_name("key")),
            "shorthand_property_identifier" => literal_key(parsed, Some(child)),
            _ => None,
        };
        if let Some(key) = key {
            keys.insert(key);
        }
        if child.kind() == "spread_element" {
            has_spread = true;
        }
    }
    (keys, has_spread)
}

fn has_marker(parsed: &ParsedFile, node: Option<Node<'_>>, markers: &[&str]) -> bool {
    let text = text_of(parsed, node);
    markers.iter().any(|marker| text.contains(marker))
}

fn is_zod_coupled(parsed: &ParsedFile, decl: Node<'_>, value: Node<'_>) -> bool {
    let satisfied = if value.kind() == "satisfies_expression" && value.named_child_count() > 1 {
        value.named_child(1)
    } else {
        None
    };
    has_marker(parsed, decl.child_by_field_name("type"), ZOD_COUPLED_MARKERS)
        || has_marker(parsed, satisfied, ZOD_COUPLED_MARKERS)
}

fn key_preserving_object<'a>(parsed: &ParsedFile, found: Node<'a>) -> Option<Node<'a>> {
    let function = found.child_by_field_name("function")?;
    if function.kind() != "member_expression" {
        return None;
    }
    let property = text_of(parsed, function.child_by_field_name("property"));
    if !KEY_PRESERVING_METHODS.contains(property) {
        return None;
    }
    function.child_by_field_name("object")
}

fn zod_object_argument(found: Node<'_>) -> Option<Node<'_>> {
    found
        .child_by_field_name("arguments")
        .filter(|args| args.named_child_count() > 0)
        .and_then(|args| args.named_child(0))
        .filter(|object| object.kind() == "object")
}

fn unwrap_zod_object<'a>(parsed: &ParsedFile, node: Node<'a>) -> Option<Node<'a>> {
    let mut current = unwrap_parens(Some(node));
    while let Some(found) = current {
        if found.kind() != "call_expression" {
            return None;
        }
        if callee_text(parsed, found) == "z.object" {
            return zod_object_argument(found);
        }
        current = Some(key_preserving_object(parsed, found)?);
    }
    None
}

fn is_const_declarator(decl: Node<'_>) -> bool {
    let Some(parent) = decl.parent() else {
        return false;
    };
    parent.kind() == "lexical_declaration" && {
        let mut cursor = parent.walk();
        parent.children(&mut cursor).any(|child| child.kind() == "const")
    }
}

pub(super) fn schema_from_declarator<'a>(parsed: &'a ParsedFile, decl: Node<'a>) -> Option<ZodSchema<'a>> {
    if !is_const_declarator(decl) {
        return None;
    }
    let name_node = decl.child_by_field_name("name")?;
    let value = decl.child_by_field_name("value")?;
    if name_node.kind() != "identifier" || is_zod_coupled(parsed, decl, value) {
        return None;
    }
    let object = unwrap_zod_object(parsed, value)?;
    let name = parsed.node_text(name_node);
    let (keys, has_spread) = object_literal_keys(parsed, object);
    if name.is_empty() || keys.is_empty() {
        return None;
    }
    Some(ZodSchema {
        name,
        stem: normalize_stem(name),
        keys,
        has_spread,
    })
}
fn type_property_keys<'a>(parsed: &'a ParsedFile, body: Node<'_>) -> Names<'a> {
    let mut keys = Names::default();
    for child in named_children(body) {
        if NON_DATA_MEMBER_KINDS.contains(&child.kind()) {
            return Names::default();
        }
        if child.kind() == "property_signature"
            && let Some(key) = literal_key(parsed, child.child_by_field_name("name"))
        {
            keys.insert(key);
        }
    }
    keys
}

type DeclaredShape<'a> = (Node<'a>, &'a str, Names<'a>);

fn has_extends(interface: Node<'_>) -> bool {
    named_children(interface)
        .iter()
        .any(|child| child.kind() == "extends_type_clause")
}

fn declared_shape<'a>(parsed: &'a ParsedFile, decl: Node<'a>) -> Option<DeclaredShape<'a>> {
    let name = text_of(parsed, decl.child_by_field_name("name"));
    if name.is_empty() || name.ends_with(PROPS_SUFFIX) {
        return None;
    }
    let body = match decl.kind() {
        "interface_declaration" => {
            if has_extends(decl) {
                return None;
            }
            decl.child_by_field_name("body")?
        }
        "type_alias_declaration" => {
            let value = decl
                .child_by_field_name("value")
                .filter(|node| node.kind() == "object_type")?;
            if has_marker(parsed, Some(value), ZOD_DERIVED_MARKERS) {
                return None;
            }
            value
        }
        _ => return None,
    };
    let keys = type_property_keys(parsed, body);
    (!keys.is_empty()).then_some((decl, name, keys))
}

pub(super) fn declared_type_shapes<'a>(parsed: &'a ParsedFile) -> Vec<DeclaredShape<'a>> {
    let mut shapes: Vec<DeclaredShape<'a>> = parsed
        .nodes_of(&["interface_declaration"])
        .into_iter()
        .filter_map(|interface| declared_shape(parsed, interface))
        .collect();
    shapes.extend(
        parsed
            .nodes_of(&["type_alias_declaration"])
            .into_iter()
            .filter_map(|alias| declared_shape(parsed, alias)),
    );
    shapes
}

pub(super) fn matching_schema<'a, 'text>(
    name: &str,
    keys: &Names<'text>,
    schemas: &'a [ZodSchema<'text>],
) -> Option<&'a ZodSchema<'text>> {
    let type_stem = normalize_stem(name);
    schemas.iter().find(|schema| {
        let stem_match = !schema.stem.is_empty()
            && type_stem == schema.stem
            && keys.intersection(&schema.keys).count() >= MIN_STEM_SHARED_KEYS;
        let exact_match = !schema.has_spread && keys.len() >= MIN_EXACT_MATCH_KEYS && keys == &schema.keys;
        stem_match || exact_match
    })
}
