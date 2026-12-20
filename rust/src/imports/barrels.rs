use rustc_hash::{FxHashMap, FxHashSet};
use tree_sitter::Node;

use crate::imports::edges::SourceFile;
use crate::imports::paths::basename;
use crate::imports::python_statements::parse_python_ast;
use crate::syntax::node_text;

pub const SCRIPT_INDEX_NAMES: &[&str] = &[
    "index.ts",
    "index.tsx",
    "index.js",
    "index.jsx",
    "index.mts",
    "index.cts",
    "index.mjs",
    "index.cjs",
];
pub const PACKAGE_INIT: &str = "__init__.py";

const IMPORT_KINDS: &[&str] = &["import_statement", "import_from_statement", "future_import_statement"];

fn single_child<'a>(statement: Node<'a>, kind: &str) -> Option<Node<'a>> {
    if statement.kind() != "expression_statement" || statement.named_child_count() != 1 {
        return None;
    }
    let child = statement.named_child(0)?;
    (child.kind() == kind).then_some(child)
}

fn is_plain_string(text: &str, node: Node<'_>) -> bool {
    if node.kind() != "string" {
        return false;
    }
    let raw = node_text(text, node);
    let Some(quote) = raw.find(['\'', '"']) else {
        return false;
    };
    if raw[..quote]
        .bytes()
        .any(|byte| matches!(byte, b'f' | b'F' | b'b' | b'B'))
    {
        return false;
    }
    let mut cursor = node.walk();
    !node
        .named_children(&mut cursor)
        .any(|child| child.kind() == "interpolation")
}

fn is_string_expression(text: &str, statement: Node<'_>) -> bool {
    let Some(value) = single_child(statement, "string").or_else(|| single_child(statement, "concatenated_string"))
    else {
        return false;
    };
    if value.kind() == "string" {
        return is_plain_string(text, value);
    }
    let mut inner = value.walk();
    let mut parts = value.named_children(&mut inner);
    parts
        .next()
        .is_some_and(|first| is_plain_string(text, first) && parts.all(|part| is_plain_string(text, part)))
}

fn is_all_assignment(text: &str, statement: Node<'_>) -> bool {
    let Some(assignment) = single_child(statement, "assignment") else {
        return false;
    };
    let Some(left) = assignment.child_by_field_name("left") else {
        return false;
    };
    if left.kind() != "identifier" || node_text(text, left) != "__all__" {
        return false;
    }
    if assignment.child_by_field_name("type").is_some() {
        return false;
    }
    assignment
        .child_by_field_name("right")
        .is_some_and(|right| right.kind() != "assignment")
}

fn is_python_barrel(text: &str) -> bool {
    if text.trim().is_empty() {
        return true;
    }
    let Some(tree) = parse_python_ast(text) else {
        return false;
    };
    let root = tree.root_node();
    let mut cursor = root.walk();
    root.named_children(&mut cursor).all(|statement| {
        IMPORT_KINDS.contains(&statement.kind())
            || is_all_assignment(text, statement)
            || is_string_expression(text, statement)
    })
}

pub fn is_pure_barrel(path: &str, text: &str) -> bool {
    let name = basename(path);
    SCRIPT_INDEX_NAMES.contains(&name) || (name == PACKAGE_INIT && is_python_barrel(text))
}

pub fn is_pure_barrel_source(source: &SourceFile) -> bool {
    let name = basename(&source.path);
    SCRIPT_INDEX_NAMES.contains(&name) || (name == PACKAGE_INIT && is_python_barrel(source.text()))
}

pub fn pure_barrels(sources: &FxHashMap<String, SourceFile>) -> FxHashSet<String> {
    sources
        .iter()
        .filter(|(_, source)| is_pure_barrel_source(source))
        .map(|(path, _)| path.clone())
        .collect()
}
