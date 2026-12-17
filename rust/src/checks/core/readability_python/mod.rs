use tree_sitter::Node;

use crate::checks::definitions::FileCheck;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::ParsedFile;
use crate::syntax::parsing::is_docstring;

mod code_golf;
mod encoded_data;
mod simple;
mod stubs;

#[cfg(test)]
mod tests;

pub const FILE_CHECKS: &[FileCheck] = &[
    simple::INIT_FILES,
    stubs::PRODUCTION_STUBS,
    code_golf::CODE_GOLF,
    simple::BANNED_MATCH,
    simple::BANNED_DUNDER_ALL,
    simple::REDUNDANT_IMPORT_ALIASES,
    simple::REEXPORT_BARRELS,
    simple::BYPASSES,
    encoded_data::ENCODED_DATA,
];

pub(crate) fn children<'a>(node: Node<'a>) -> Vec<Node<'a>> {
    let mut cursor = node.walk();
    node.named_children(&mut cursor).collect()
}

pub(crate) fn finding(
    parsed: &ParsedFile,
    node: Node<'_>,
    check_id: &'static str,
    severity: Severity,
    message: impl Into<String>,
) -> Finding {
    Finding::code(
        parsed.path.clone(),
        crate::syntax::line_of(node),
        check_id,
        severity,
        message,
    )
}

pub(crate) fn unwrap_expression<'a>(mut node: Node<'a>) -> Node<'a> {
    while node.kind() == "expression_statement" && node.named_child_count() == 1 {
        let Some(child) = node.named_child(0) else {
            break;
        };
        node = child;
    }
    node
}

pub(crate) fn is_docstring_statement(node: Node<'_>) -> bool {
    if node.kind() == "docstring" {
        return true;
    }
    let inner = unwrap_expression(node);
    if inner == node || !matches!(inner.kind(), "string" | "docstring") {
        return false;
    }
    is_docstring(inner)
}

pub(crate) fn is_ellipsis<'a>(mut node: Node<'a>) -> bool {
    loop {
        if !matches!(node.kind(), "expression_statement" | "parenthesized_expression") || node.named_child_count() != 1
        {
            return node.kind() == "ellipsis";
        }
        let Some(child) = node.named_child(0) else {
            return false;
        };
        node = child;
    }
}

pub(crate) fn sole_statement<'a>(body: Node<'a>) -> Option<Node<'a>> {
    let mut statements = children(body)
        .into_iter()
        .filter(|child| child.kind() != "comment" && !is_docstring_statement(*child));
    let first = statements.next()?;
    if statements.next().is_some() { None } else { Some(first) }
}

pub(crate) fn migration_exempt(parsed: &ParsedFile) -> bool {
    parsed.pure_path().parent().is_some_and(|parent| {
        parent.components().any(|component| {
            let part = component.as_os_str().to_string_lossy().to_lowercase();
            matches!(part.as_str(), "alembic" | "migrate") || part.contains("migration")
        })
    })
}

pub(crate) fn is_python_init(parsed: &ParsedFile) -> bool {
    parsed.language == crate::syntax::Language::Python
        && (parsed.path == "__init__.py"
            || parsed.path.ends_with("/__init__.py")
            || parsed.path.ends_with("\\__init__.py"))
}

pub(crate) fn is_future_import(parsed: &ParsedFile, node: Node<'_>) -> bool {
    node.kind() == "future_import_statement"
        || (node.kind() == "import_from_statement"
            && node
                .child_by_field_name("module_name")
                .is_some_and(|module| parsed.node_text(module) == "__future__"))
}
