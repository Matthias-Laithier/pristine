use tree_sitter::Node;

use crate::checks::composition::architecture_b::common::{field_children, named_children};
use crate::imports::python_statements::parse_python_ast;
use crate::syntax::node_text;

fn imported_root(text: &str, name: Node<'_>) -> String {
    let imported = if name.kind() == "aliased_import" {
        name.child_by_field_name("name").unwrap_or(name)
    } else {
        name
    };
    node_text(text, imported).split('.').next().unwrap_or("").to_string()
}

fn statement_imports(text: &str, node: Node<'_>, output: &mut Vec<(String, usize)>) {
    let line = node.start_position().row + 1;
    if node.kind() == "import_statement" {
        output.extend(
            field_children(node, "name")
                .into_iter()
                .map(|name| (imported_root(text, name), line)),
        );
        return;
    }
    let Some(module) = node.child_by_field_name("module_name") else {
        return;
    };
    let raw = node_text(text, module);
    if !raw.starts_with('.') && !raw.is_empty() {
        output.push((raw.split('.').next().unwrap_or("").to_string(), line));
    }
}

fn is_import(node: Node<'_>) -> bool {
    matches!(
        node.kind(),
        "import_statement" | "import_from_statement" | "future_import_statement"
    )
}

pub(super) fn runtime_py_imports(text: &str) -> Vec<(String, usize)> {
    let Some(tree) = parse_python_ast(text) else {
        return Vec::new();
    };
    let mut output = Vec::new();
    let mut pending = named_children(tree.root_node());
    pending.reverse();
    while let Some(node) = pending.pop() {
        if skipped_branch(text, node) {
            continue;
        }
        if is_import(node) {
            statement_imports(text, node, &mut output);
            continue;
        }
        match node.kind() {
            "if_statement" => {
                let Some(ordered) = if_branch_statements(text, node) else {
                    continue;
                };
                push_ordered(&mut pending, ordered);
            }
            "try_statement" => push_ordered(&mut pending, try_branch_statements(node)),
            _ => push_ordered(&mut pending, named_children(node)),
        }
    }
    output
}

fn type_checking_condition(text: &str, mut node: Node<'_>) -> bool {
    while node.kind() == "parenthesized_expression" && node.named_child_count() == 1 {
        let Some(inner) = node.named_child(0) else {
            break;
        };
        node = inner;
    }
    if node.kind() == "identifier" {
        return node_text(text, node) == "TYPE_CHECKING";
    }
    node.kind() == "attribute"
        && node
            .child_by_field_name("attribute")
            .is_some_and(|attribute| node_text(text, attribute) == "TYPE_CHECKING")
}

fn handler_catches_import_error(text: &str, handler: Node<'_>) -> bool {
    let raw = node_text(text, handler);
    let header = raw.split(':').next().unwrap_or(raw);
    let Some(mut exception) = header.strip_prefix("except") else {
        return false;
    };
    exception = exception.trim();
    if exception.is_empty() {
        return true;
    }
    let normalized = exception.split_whitespace().collect::<Vec<_>>().join(" ");
    exception = normalized.as_str();
    if let Some((kind, _)) = exception.split_once(" as ") {
        exception = kind.trim();
    }
    if exception.starts_with('(') && exception.ends_with(')') {
        return exception[1..exception.len() - 1]
            .split(',')
            .any(|name| matches!(name.trim(), "ImportError" | "ModuleNotFoundError"));
    }
    matches!(exception, "ImportError" | "ModuleNotFoundError")
}

pub(super) fn skipped_branch(text: &str, node: Node<'_>) -> bool {
    node.kind() == "try_statement"
        && named_children(node)
            .into_iter()
            .any(|child| child.kind() == "except_clause" && handler_catches_import_error(text, child))
}

fn block_statements(node: Option<Node<'_>>) -> Vec<Node<'_>> {
    node.map(named_children).unwrap_or_default()
}

pub(super) fn push_ordered<'a>(pending: &mut Vec<Node<'a>>, ordered: Vec<Node<'a>>) {
    pending.extend(ordered.into_iter().rev());
}

fn type_condition(text: &str, node: Node<'_>) -> bool {
    node.child_by_field_name("condition")
        .is_some_and(|condition| type_checking_condition(text, condition))
}

fn push_alternative<'a>(text: &str, alternative: Node<'a>, ordered: &mut Vec<Node<'a>>, skip_remaining: &mut bool) {
    match alternative.kind() {
        "elif_clause" => {
            if *skip_remaining || type_condition(text, alternative) {
                *skip_remaining = true;
                return;
            }
            ordered.extend(block_statements(alternative.child_by_field_name("consequence")));
        }
        "else_clause" if !*skip_remaining => {
            ordered.extend(block_statements(alternative.child_by_field_name("body")));
        }
        _ => {}
    }
}

pub(super) fn if_branch_statements<'a>(text: &str, node: Node<'a>) -> Option<Vec<Node<'a>>> {
    if type_condition(text, node) {
        return None;
    }
    let mut ordered = block_statements(node.child_by_field_name("consequence"));
    let mut skip_remaining = false;
    for alternative in named_children(node) {
        push_alternative(text, alternative, &mut ordered, &mut skip_remaining);
    }
    Some(ordered)
}

fn clause_body<'a>(child: Node<'a>, kind: &str) -> Option<Node<'a>> {
    if kind == "else_clause" {
        return child.child_by_field_name("body");
    }
    named_children(child).into_iter().find(|inner| inner.kind() == "block")
}

fn extend_clause<'a>(ordered: &mut Vec<Node<'a>>, children: &[Node<'a>], kind: &str) {
    for child in children.iter().filter(|child| child.kind() == kind) {
        ordered.extend(block_statements(clause_body(*child, kind)));
    }
}

pub(super) fn try_branch_statements(node: Node<'_>) -> Vec<Node<'_>> {
    let children = named_children(node);
    let mut ordered = block_statements(node.child_by_field_name("body"));
    for kind in ["else_clause", "finally_clause", "except_clause"] {
        extend_clause(&mut ordered, &children, kind);
    }
    ordered
}
