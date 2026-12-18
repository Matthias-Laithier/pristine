use rustc_hash::FxHashSet;
use tree_sitter::Node;

use super::super::super::python_dump::{
    CLASS_KIND, DECORATED_KIND, FUNCTION_KIND, for_each_child, for_each_named_child, text_of,
};

const TARGET_GROUP_KINDS: &[&str] = &[
    "pattern_list",
    "tuple_pattern",
    "list_pattern",
    "tuple",
    "list",
    "parenthesized_expression",
    "list_splat_pattern",
    "splat_pattern",
];
const VALUE_PATTERN_KINDS: &[&str] = &[
    "dotted_name",
    "attribute",
    "string",
    "integer",
    "float",
    "true",
    "false",
    "none",
];
const BOUNDARY_KINDS: &[&str] = &[FUNCTION_KIND, CLASS_KIND, "lambda", DECORATED_KIND];

static PYTHON_SYMBOLS: std::sync::OnceLock<Symbols> = std::sync::OnceLock::new();

#[derive(Clone, Copy)]
pub struct Symbols {
    pub comment: u16,
    pub semicolon: u16,
}

pub fn python_symbols(root: Node<'_>) -> Symbols {
    *PYTHON_SYMBOLS.get_or_init(|| {
        let language = root.language();
        Symbols {
            comment: language.id_for_node_kind("comment", true),
            semicolon: language.id_for_node_kind(";", false),
        }
    })
}

pub fn collect_target_names<'a>(text: &'a str, node: Node<'_>, names: &mut FxHashSet<&'a str>) {
    match node.kind() {
        "identifier" => {
            names.insert(text_of(text, node));
        }
        kind if TARGET_GROUP_KINDS.contains(&kind) => {
            for_each_named_child(node, |child| collect_target_names(text, child, names));
        }
        _ => {}
    }
}

pub fn collect_alias_names<'a>(text: &'a str, node: Node<'_>, names: &mut FxHashSet<&'a str>) {
    if node.kind() == "as_pattern_target" {
        for_each_named_child(node, |child| collect_alias_names(text, child, names));
        return;
    }
    collect_target_names(text, node, names);
}

pub fn collect_comp_walrus<'a>(text: &'a str, comprehension: Node<'_>, names: &mut FxHashSet<&'a str>) {
    let mut pending: Vec<Node<'_>> = Vec::new();
    for_each_named_child(comprehension, |child| pending.push(child));
    while let Some(node) = pending.pop() {
        if node.kind() == "named_expression"
            && let Some(name) = node.child_by_field_name("name")
        {
            names.insert(text_of(text, name));
        }
        if BOUNDARY_KINDS.contains(&node.kind()) {
            continue;
        }
        for_each_named_child(node, |child| pending.push(child));
    }
}

pub fn collect_pattern_bindings<'a>(text: &'a str, node: Node<'_>, names: &mut FxHashSet<&'a str>) {
    match node.kind() {
        "identifier" => {
            names.insert(text_of(text, node));
        }
        kind if VALUE_PATTERN_KINDS.contains(&kind) => {}
        "keyword_pattern" => collect_keyword_pattern(text, node, names),
        "dict_pattern" => collect_dict_pattern(text, node, names),
        "as_pattern" => collect_as_pattern(text, node, names),
        "splat_pattern" => collect_splat_pattern(text, node, names),
        _ => for_each_named_child(node, |child| collect_pattern_bindings(text, child, names)),
    }
}

fn collect_dict_pattern<'a>(text: &'a str, node: Node<'_>, names: &mut FxHashSet<&'a str>) {
    for_each_child(node, |child, field| {
        if child.is_named() && field != Some("key") {
            collect_pattern_bindings(text, child, names);
        }
    });
}

fn collect_splat_pattern<'a>(text: &'a str, node: Node<'_>, names: &mut FxHashSet<&'a str>) {
    for_each_named_child(node, |child| {
        if child.kind() == "identifier" {
            names.insert(text_of(text, child));
        } else {
            collect_pattern_bindings(text, child, names);
        }
    });
}

fn collect_keyword_pattern<'a>(text: &'a str, node: Node<'_>, names: &mut FxHashSet<&'a str>) {
    let key = node.child_by_field_name("name");
    for_each_named_child(node, |child| {
        if Some(child) != key {
            collect_pattern_bindings(text, child, names);
        }
    });
}

fn collect_as_pattern<'a>(text: &'a str, node: Node<'_>, names: &mut FxHashSet<&'a str>) {
    let alias = node.child_by_field_name("alias");
    for_each_named_child(node, |child| {
        if Some(child) == alias {
            collect_alias_names(text, child, names);
        } else {
            collect_pattern_bindings(text, child, names);
        }
    });
}
