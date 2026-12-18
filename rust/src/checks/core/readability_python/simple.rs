mod bypasses;
mod dunder_all;

pub(crate) use bypasses::BYPASSES;
pub(crate) use dunder_all::BANNED_DUNDER_ALL;

use tree_sitter::Node;

use crate::checks::definitions::{CheckLanguages, FileCheck};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::{Language, ParsedFile};

use super::contract::{
    children, finding, is_docstring_statement, is_future_import, is_python_init, migration_exempt, unwrap_expression,
};

const INIT_MESSAGE: &str = "__init__.py must be empty; move definitions and re-exports to named modules";
const MATCH_MESSAGE: &str =
    "Python match/case statements are banned; use if/elif/else instead (or a dict literal for 3+ constant values)";
const BARREL_MESSAGE: &str =
    "Pure Python re-export module is banned; remove the barrel and import directly from the owning modules";

pub(crate) const INIT_FILES: FileCheck = FileCheck {
    check_id: "STR-20",
    title: "Empty __init__.py",
    summary: "Python __init__.py files containing any statement. Tests and migration directories are exempt.",
    languages: CheckLanguages::PythonOnly,
    run: check_init_files,
};

pub(crate) const BANNED_MATCH: FileCheck = FileCheck {
    check_id: "STR-26",
    title: "Banned Python Match Statements",
    summary: "Python match/case statements. Use if/elif/else instead (or a dict literal for 3+ constant values).",
    languages: CheckLanguages::PythonOnly,
    run: check_banned_match,
};

pub(crate) const REDUNDANT_IMPORT_ALIASES: FileCheck = FileCheck {
    check_id: "STR-28",
    title: "Redundant Python Import Aliases",
    summary: concat!(
        "Redundant Python self-aliases (import x as x, from m import x as x) used as PEP 484 re-export markers. ",
        "Tests and .pyi stubs are exempt."
    ),
    languages: CheckLanguages::PythonOnly,
    run: check_redundant_import_aliases,
};

pub(crate) const REEXPORT_BARRELS: FileCheck = FileCheck {
    check_id: "STR-29",
    title: "Python Re-Export Barrel Modules",
    summary: concat!(
        "Named Python .py modules whose only executable statements are imports, including at least one from-import. ",
        "__init__.py (covered by STR-20), .pyi stubs, tests, and migration directories are exempt."
    ),
    languages: CheckLanguages::PythonOnly,
    run: check_reexport_barrels,
};

fn check_init_files(parsed: &ParsedFile) -> Vec<Finding> {
    if !is_python_init(parsed) || parsed.is_test || migration_exempt(parsed) {
        return Vec::new();
    }
    children(parsed.root())
        .into_iter()
        .filter(|node| node.kind() != "comment")
        .map(|node| finding(parsed, node, "STR-20", Severity::Error, INIT_MESSAGE))
        .collect()
}

fn check_banned_match(parsed: &ParsedFile) -> Vec<Finding> {
    if parsed.language != Language::Python || !parsed.text.contains("match") {
        return Vec::new();
    }
    parsed
        .nodes_of(&["match_statement"])
        .into_iter()
        .map(|node| finding(parsed, node, "STR-26", Severity::Error, MATCH_MESSAGE))
        .collect()
}

fn alias_applies(parsed: &ParsedFile) -> bool {
    parsed.language == Language::Python
        && !parsed.is_test
        && !parsed.path.ends_with(".pyi")
        && parsed.text.contains("as")
}

fn redundant_alias(parsed: &ParsedFile, node: Node<'_>) -> bool {
    let (Some(name), Some(alias)) = (node.child_by_field_name("name"), node.child_by_field_name("alias")) else {
        return false;
    };
    parsed.node_text(name) == parsed.node_text(alias)
}

fn alias_message(parsed: &ParsedFile, node: Node<'_>) -> String {
    let name = node
        .child_by_field_name("name")
        .map_or("", |name| parsed.node_text(name));
    format!(
        "Redundant Python import alias '{name} as {name}' is banned; drop the redundant alias and import directly from the owning module"
    )
}

fn check_redundant_import_aliases(parsed: &ParsedFile) -> Vec<Finding> {
    if !alias_applies(parsed) {
        return Vec::new();
    }
    parsed
        .nodes_of(&["aliased_import"])
        .into_iter()
        .filter(|node| redundant_alias(parsed, *node))
        .map(|node| finding(parsed, node, "STR-28", Severity::Error, alias_message(parsed, node)))
        .collect()
}

fn barrel_applies(parsed: &ParsedFile) -> bool {
    parsed.language == Language::Python
        && parsed.text.contains("from")
        && parsed.text.contains("import")
        && !is_python_init(parsed)
        && !parsed.path.ends_with(".pyi")
        && !parsed.is_test
        && !migration_exempt(parsed)
}

fn barrel_statements(parsed: &ParsedFile) -> Option<Vec<Node<'_>>> {
    let mut statements: Vec<Node<'_>> = children(parsed.root())
        .into_iter()
        .filter(|node| {
            let kind = unwrap_expression(*node).kind();
            kind != "comment" && kind != "pass_statement"
        })
        .collect();
    if statements.first().is_some_and(|node| is_docstring_statement(*node)) {
        statements.remove(0);
    }
    (!statements.is_empty()).then_some(statements)
}

fn first_regular_from_import<'a>(parsed: &ParsedFile, statements: &[Node<'a>]) -> Option<Node<'a>> {
    let mut first = None;
    for statement in statements.iter().map(|node| unwrap_expression(*node)) {
        if !matches!(
            statement.kind(),
            "import_statement" | "import_from_statement" | "future_import_statement"
        ) {
            return None;
        }
        if first.is_none() && statement.kind() == "import_from_statement" && !is_future_import(parsed, statement) {
            first = Some(statement);
        }
    }
    first
}

fn check_reexport_barrels(parsed: &ParsedFile) -> Vec<Finding> {
    if !barrel_applies(parsed) {
        return Vec::new();
    }
    let Some(statements) = barrel_statements(parsed) else {
        return Vec::new();
    };
    first_regular_from_import(parsed, &statements)
        .map(|node| finding(parsed, node, "STR-29", Severity::Error, BARREL_MESSAGE))
        .into_iter()
        .collect()
}
