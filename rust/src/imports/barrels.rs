//! Barrel-file detection: script index files and Python package initialisers
//! whose entire module body re-exports.

use rustc_hash::{FxHashMap, FxHashSet};

use crate::imports::edges::SourceFile;
use crate::imports::paths::basename;
use crate::imports::python_statements::parse_python_ast;
use tree_sitter::Node;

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

fn node_text<'a>(text: &'a str, node: Node<'_>) -> &'a str {
    text.get(node.byte_range()).unwrap_or("")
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
    if statement.kind() != "expression_statement" {
        return false;
    }
    let mut cursor = statement.walk();
    let children: Vec<Node<'_>> = statement.named_children(&mut cursor).collect();
    let [value] = children.as_slice() else {
        return false;
    };
    if value.kind() == "string" {
        return is_plain_string(text, *value);
    }
    if value.kind() == "concatenated_string" {
        let mut inner = value.walk();
        let parts: Vec<Node<'_>> = value.named_children(&mut inner).collect();
        return !parts.is_empty() && parts.iter().all(|part| is_plain_string(text, *part));
    }
    false
}

fn is_all_assignment(text: &str, statement: Node<'_>) -> bool {
    if statement.kind() != "expression_statement" {
        return false;
    }
    let mut cursor = statement.walk();
    let children: Vec<Node<'_>> = statement.named_children(&mut cursor).collect();
    let [assignment] = children.as_slice() else {
        return false;
    };
    if assignment.kind() != "assignment" {
        return false;
    }
    let Some(left) = assignment.child_by_field_name("left") else {
        return false;
    };
    if left.kind() != "identifier" || node_text(text, left) != "__all__" {
        return false;
    }
    // Annotated assignments are `ast.AnnAssign`, not `ast.Assign`.
    if assignment.child_by_field_name("type").is_some() {
        return false;
    }
    // `__all__ = other = [...]` has multiple targets in the Python AST.
    assignment
        .child_by_field_name("right")
        .map(|right| right.kind() != "assignment")
        .unwrap_or(false)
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
    for statement in root.named_children(&mut cursor) {
        if IMPORT_KINDS.contains(&statement.kind())
            || is_all_assignment(text, statement)
            || is_string_expression(text, statement)
        {
            continue;
        }
        return false;
    }
    true
}

fn is_script_index(name: &str) -> bool {
    SCRIPT_INDEX_NAMES.contains(&name)
}

pub fn is_pure_barrel(path: &str, text: &str) -> bool {
    let name = basename(path);
    if is_script_index(name) {
        return true;
    }
    name == PACKAGE_INIT && is_python_barrel(text)
}

pub fn is_pure_barrel_source(source: &SourceFile) -> bool {
    let name = basename(&source.path);
    if is_script_index(name) {
        return true;
    }
    name == PACKAGE_INIT && is_python_barrel(source.text())
}

pub fn pure_barrels(sources: &FxHashMap<String, SourceFile>) -> FxHashSet<String> {
    sources
        .iter()
        .filter(|(_, source)| is_pure_barrel_source(source))
        .map(|(path, _)| path.clone())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn script_index_files_are_always_barrels() {
        assert!(is_pure_barrel("src/pkg/index.ts", "export const value = compute();"));
        assert!(is_pure_barrel("index.tsx", ""));
        assert!(!is_pure_barrel("src/pkg/app.ts", "export const value = compute();"));
    }

    #[test]
    fn python_init_with_only_imports_and_all_is_a_barrel() {
        let source = "\"\"\"Package docs.\"\"\"\nimport os\nfrom .mod import thing\n__all__ = [\"thing\"]\n";
        assert!(is_pure_barrel("pkg/__init__.py", source));
        assert!(is_pure_barrel("pkg/__init__.py", ""));
        assert!(is_pure_barrel("pkg/__init__.py", "   \n\t"));
    }

    #[test]
    fn python_init_with_code_is_not_a_barrel() {
        assert!(!is_pure_barrel(
            "pkg/__init__.py",
            "import os\n\ndef helper():\n    return 1\n"
        ));
        assert!(!is_pure_barrel("pkg/__init__.py", "value = 1\n"));
        assert!(!is_pure_barrel("pkg/__init__.py", "f\"doc {value}\"\n"));
        assert!(!is_pure_barrel("pkg/__init__.py", "f\"doc\"\n"));
        assert!(!is_pure_barrel("pkg/__init__.py", "b\"doc\"\n"));
    }

    #[test]
    fn chained_all_assignment_is_not_a_barrel() {
        assert!(!is_pure_barrel("pkg/__init__.py", "__all__ = other = [\"thing\"]\n"));
    }

    #[test]
    fn future_import_is_a_barrel_statement() {
        assert!(is_pure_barrel(
            "pkg/__init__.py",
            "from __future__ import annotations\nfrom .thing import value\n"
        ));
    }

    #[test]
    fn only_python_files_named_init_are_checked() {
        assert!(!is_pure_barrel("pkg/setup.py", "import os\n"));
    }

    #[test]
    fn pure_barrels_filters_sources() {
        let mut sources = FxHashMap::default();
        sources.insert(
            "pkg/__init__.py".to_string(),
            SourceFile::new("pkg/__init__.py", "from .thing import value\n"),
        );
        sources.insert(
            "pkg/app.py".to_string(),
            SourceFile::new("pkg/app.py", "from .thing import value\n"),
        );
        let barrels = pure_barrels(&sources);
        assert!(barrels.contains("pkg/__init__.py"));
        assert!(!barrels.contains("pkg/app.py"));
    }
}
