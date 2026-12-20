use crate::checks::composition::architecture_a::common::{field_children, import_name, python_string_value};
use crate::imports::python_statements::parse_python_ast;
use crate::syntax::{named_children, node_text};
use rustc_hash::FxHashSet;
use tree_sitter::Node;

fn from_import_names(text: &str, statement: Node<'_>, package: &str, imported: &mut Vec<String>) {
    let raw_module = statement
        .child_by_field_name("module_name")
        .map(|module| node_text(text, module))
        .unwrap_or("");
    let level = raw_module.bytes().take_while(|byte| *byte == b'.').count();
    let module = raw_module.trim_start_matches('.');
    let relative_or_package =
        level == 1 || (level == 0 && !module.is_empty() && module.split('.').any(|part| part == package));
    if !relative_or_package {
        return;
    }
    for name in field_children(statement, "name") {
        if let Some((local, _)) = import_name(text, name) {
            imported.push(local.to_string());
        }
    }
}

fn targets_all(text: &str, assignment: Node<'_>) -> bool {
    let Some(left) = assignment.child_by_field_name("left") else {
        return false;
    };
    match left.kind() {
        "identifier" => node_text(text, left) == "__all__",
        "pattern_list" | "tuple_pattern" | "expression_list" => named_children(left)
            .iter()
            .any(|target| target.kind() == "identifier" && node_text(text, *target) == "__all__"),
        _ => false,
    }
}

fn all_literal<'a>(text: &str, statement: Node<'a>) -> Option<Node<'a>> {
    if statement.kind() != "expression_statement" {
        return None;
    }
    let assignment = *named_children(statement).first()?;
    if assignment.kind() != "assignment" || !targets_all(text, assignment) {
        return None;
    }
    let right = assignment.child_by_field_name("right")?;
    matches!(right.kind(), "list" | "tuple").then_some(right)
}

fn collect_exports(text: &str, right: Node<'_>, exports: &mut FxHashSet<String>) {
    for element in named_children(right) {
        if element.kind() == "string"
            && let Some(value) = python_string_value(text, element)
        {
            exports.insert(value);
        }
    }
}

pub fn python_exports(text: &str, package: &str) -> FxHashSet<String> {
    if !text.contains("__all__") {
        return FxHashSet::default();
    }
    let Some(tree) = parse_python_ast(text) else {
        return FxHashSet::default();
    };
    let mut exports: FxHashSet<String> = FxHashSet::default();
    let mut imported: Vec<String> = Vec::new();
    for statement in named_children(tree.root_node()) {
        if statement.kind() == "import_from_statement" {
            from_import_names(text, statement, package, &mut imported);
            continue;
        }
        if let Some(right) = all_literal(text, statement) {
            collect_exports(text, right, &mut exports);
        }
    }
    let ok = !exports.is_empty() && imported.iter().any(|local| exports.contains(local));
    if ok { exports } else { FxHashSet::default() }
}
