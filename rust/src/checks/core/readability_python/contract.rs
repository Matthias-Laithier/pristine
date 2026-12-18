use tree_sitter::Node;

use crate::reports::findings::{Finding, Severity};
use crate::syntax::parsing::is_docstring;
use crate::syntax::{Language, ParsedFile};

pub(crate) use crate::syntax::named_children as children;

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

fn only_child<'a>(node: Node<'a>) -> Option<Node<'a>> {
    let children = children(node);
    match children.as_slice() {
        [child] => Some(*child),
        _ => None,
    }
}

pub(crate) fn unwrap_expression<'a>(mut node: Node<'a>) -> Node<'a> {
    while node.kind() == "expression_statement" {
        let Some(child) = only_child(node) else {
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
    inner != node && matches!(inner.kind(), "string" | "docstring") && is_docstring(inner)
}

pub(crate) fn is_ellipsis<'a>(mut node: Node<'a>) -> bool {
    loop {
        if !matches!(node.kind(), "expression_statement" | "parenthesized_expression") {
            return node.kind() == "ellipsis";
        }
        let Some(child) = only_child(node) else {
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
    statements.next().is_none().then_some(first)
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
    parsed.language == Language::Python && parsed.path.rsplit(['/', '\\']).next() == Some("__init__.py")
}

pub(crate) fn is_future_import(parsed: &ParsedFile, node: Node<'_>) -> bool {
    node.kind() == "future_import_statement"
        || (node.kind() == "import_from_statement"
            && node
                .child_by_field_name("module_name")
                .is_some_and(|module| parsed.node_text(module) == "__future__"))
}
