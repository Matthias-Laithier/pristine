use rustc_hash::FxHashSet;
use tree_sitter::Node;

use super::super::super::python_dump::{
    CLASS_KIND, DECORATED_KIND, FUNCTION_KIND, for_each_child, for_each_named_child, text_of, unwrap_decorated,
};
use super::names::{collect_alias_names, collect_comp_walrus, collect_pattern_bindings, collect_target_names};

const COMPREHENSION_KINDS: &[&str] = &[
    "list_comprehension",
    "set_comprehension",
    "dictionary_comprehension",
    "generator_expression",
];
const CASE_PATTERN_KIND: &str = "case_pattern";
const IMPORT_KINDS: &[&str] = &["import_statement", "import_from_statement", "future_import_statement"];
const TARGET_KINDS: &[&str] = &["assignment", "augmented_assignment", "for_statement", "for_in_clause"];

pub fn collect_scope_bindings<'a>(text: &'a str, nodes: &[Node<'_>]) -> (FxHashSet<&'a str>, FxHashSet<&'a str>) {
    let mut locals = FxHashSet::default();
    let mut nonlocals = FxHashSet::default();
    let mut verbatim = FxHashSet::default();
    let mut pending: Vec<Node<'_>> = nodes.to_vec();
    while let Some(node) = pending.pop() {
        if record_local_binding(text, node, &mut locals, &mut nonlocals, &mut verbatim) {
            continue;
        }
        for_each_named_child(node, |child| pending.push(child));
    }
    locals.retain(|name| !nonlocals.contains(name) && !verbatim.contains(name));
    (locals, verbatim)
}

fn record_local_binding<'a>(
    text: &'a str,
    node: Node<'_>,
    locals: &mut FxHashSet<&'a str>,
    nonlocals: &mut FxHashSet<&'a str>,
    verbatim: &mut FxHashSet<&'a str>,
) -> bool {
    record_declaration(text, node, nonlocals, verbatim) || record_binding_site(text, node, locals)
}

fn record_declaration<'a>(
    text: &'a str,
    node: Node<'_>,
    nonlocals: &mut FxHashSet<&'a str>,
    verbatim: &mut FxHashSet<&'a str>,
) -> bool {
    match node.kind() {
        "global_statement" => bind_named(text, node, verbatim),
        "nonlocal_statement" => bind_named(text, node, nonlocals),
        kind if IMPORT_KINDS.contains(&kind) => {
            record_imports(text, node, verbatim);
            true
        }
        _ => false,
    }
}

fn record_binding_site<'a>(text: &'a str, node: Node<'_>, locals: &mut FxHashSet<&'a str>) -> bool {
    match node.kind() {
        FUNCTION_KIND | CLASS_KIND => insert_name_field(text, node, locals),
        DECORATED_KIND => insert_name_field(text, unwrap_decorated(node), locals),
        "named_expression" => {
            insert_name_field(text, node, locals);
            false
        }
        "as_pattern" | "except_clause" => record_alias(text, node, locals),
        "case_clause" => {
            record_case_patterns(text, node, locals);
            false
        }
        kind if COMPREHENSION_KINDS.contains(&kind) => {
            collect_comp_walrus(text, node, locals);
            true
        }
        kind if TARGET_KINDS.contains(&kind) => record_targets(text, node, locals),
        "lambda" => true,
        _ => false,
    }
}

fn bind_named<'a>(text: &'a str, node: Node<'_>, names: &mut FxHashSet<&'a str>) -> bool {
    for_each_named_child(node, |child| {
        names.insert(text_of(text, child));
    });
    true
}

fn record_imports<'a>(text: &'a str, node: Node<'_>, verbatim: &mut FxHashSet<&'a str>) {
    for_each_child(node, |child, field| {
        if field == Some("name")
            && let Some(name) = imported_name(text, child)
        {
            verbatim.insert(name);
        }
    });
}

fn insert_name_field<'a>(text: &'a str, node: Node<'_>, locals: &mut FxHashSet<&'a str>) -> bool {
    if let Some(name) = node.child_by_field_name("name") {
        locals.insert(text_of(text, name));
    }
    true
}

fn record_targets<'a>(text: &'a str, node: Node<'_>, locals: &mut FxHashSet<&'a str>) -> bool {
    if let Some(left) = node.child_by_field_name("left") {
        collect_target_names(text, left, locals);
    }
    false
}

fn record_alias<'a>(text: &'a str, node: Node<'_>, locals: &mut FxHashSet<&'a str>) -> bool {
    if let Some(alias) = node.child_by_field_name("alias") {
        collect_alias_names(text, alias, locals);
    }
    false
}

fn record_case_patterns<'a>(text: &'a str, node: Node<'_>, locals: &mut FxHashSet<&'a str>) {
    for_each_named_child(node, |child| {
        if child.kind() == CASE_PATTERN_KIND {
            collect_pattern_bindings(text, child, locals);
        }
    });
}

fn imported_name<'a>(text: &'a str, child: Node<'_>) -> Option<&'a str> {
    match child.kind() {
        "aliased_import" => child.child_by_field_name("alias").map(|alias| text_of(text, alias)),
        "dotted_name" => text_of(text, child).split('.').next(),
        _ => None,
    }
}
