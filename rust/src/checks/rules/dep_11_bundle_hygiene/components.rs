use super::{Bindings, COMPONENT_HOCS, DEFAULT_HOC_WRAPPERS, UNWRAP_EXPR_KINDS};
use crate::syntax::calls::callee_of;
use crate::syntax::parsing::{JSX_KINDS, returns_jsx, subtree_nodes};
use crate::syntax::{ParsedFile, named_children, node_text};
use tree_sitter::Node;
pub type Entry<'a> = (Node<'a>, String, bool);
pub fn unwrap_parsed<'a>(parsed: &ParsedFile, node: Node<'a>, unwrap_hocs: bool) -> Node<'a> {
    let mut current = node;
    while UNWRAP_EXPR_KINDS.contains(&current.kind()) {
        let children = named_children(current);
        let Some(first) = children.first() else {
            break;
        };
        current = *first;
    }
    while unwrap_hocs && current.kind() == "call_expression" {
        let callee = callee_of(&parsed.text, current);
        if !DEFAULT_HOC_WRAPPERS.contains(&callee.as_ref()) {
            break;
        }
        let Some(arguments) = current.child_by_field_name("arguments") else {
            break;
        };
        let children = named_children(arguments);
        let Some(first) = children.first() else {
            break;
        };
        current = unwrap_parsed(parsed, *first, false);
    }
    current
}
pub fn is_component_class(parsed: &ParsedFile, node: Node<'_>) -> bool {
    let heritage = named_children(node)
        .into_iter()
        .find(|child| child.kind() == "class_heritage")
        .map(|child| node_text(&parsed.text, child))
        .unwrap_or("");
    if heritage.contains("Component") {
        return true;
    }
    node.child_by_field_name("body").is_some_and(|body| {
        subtree_nodes(body)
            .iter()
            .any(|child| JSX_KINDS.contains(&child.kind()))
    })
}
pub fn is_component_call(parsed: &ParsedFile, node: Node<'_>) -> bool {
    if node.kind() != "call_expression" {
        return false;
    }
    let callee = callee_of(&parsed.text, node);
    if callee.is_empty() {
        return false;
    }
    let last = callee.rsplit('.').next().unwrap_or("");
    COMPONENT_HOCS.contains(&last) || callee.starts_with("styled.") || callee.starts_with("styled(")
}
fn is_component_value(parsed: &ParsedFile, name: &str, value: Option<Node<'_>>, bindings: &Bindings) -> bool {
    let Some(value) = value else {
        return false;
    };
    if !name.chars().next().is_some_and(char::is_uppercase) {
        return false;
    }
    let expr = unwrap_parsed(parsed, value, false);
    match expr.kind() {
        "arrow_function" | "function_expression" => name.chars().any(char::is_lowercase) || returns_jsx(expr),
        "call_expression" => is_component_call(parsed, expr),
        "class" => is_component_class(parsed, expr),
        "identifier" => bindings.get(node_text(&parsed.text, expr)).copied().unwrap_or(false),
        _ => false,
    }
}
pub fn declaration_entries<'a>(parsed: &ParsedFile, declaration: Node<'a>, bindings: &Bindings) -> Vec<Entry<'a>> {
    let name = declaration
        .child_by_field_name("name")
        .map(|node| node_text(&parsed.text, node))
        .unwrap_or("");
    match declaration.kind() {
        "function_declaration" if !name.is_empty() => vec![function_entry(declaration, name)],
        "class_declaration" | "enum_declaration" if !name.is_empty() => vec![class_entry(parsed, declaration, name)],
        "lexical_declaration" | "variable_declaration" => variable_entries(parsed, declaration, bindings),
        _ => Vec::new(),
    }
}
fn function_entry<'a>(declaration: Node<'a>, name: &str) -> Entry<'a> {
    let component = name.chars().next().is_some_and(char::is_uppercase)
        && (name.chars().any(char::is_lowercase) || returns_jsx(declaration));
    (declaration, name.to_string(), component)
}
fn class_entry<'a>(parsed: &ParsedFile, declaration: Node<'a>, name: &str) -> Entry<'a> {
    let component = declaration.kind() == "class_declaration"
        && name.chars().next().is_some_and(char::is_uppercase)
        && is_component_class(parsed, declaration);
    (declaration, name.to_string(), component)
}
fn variable_entries<'a>(parsed: &ParsedFile, declaration: Node<'a>, bindings: &Bindings) -> Vec<Entry<'a>> {
    named_children(declaration)
        .into_iter()
        .filter(|item| item.kind() == "variable_declarator")
        .filter_map(|item| {
            let target = item.child_by_field_name("name")?;
            if target.kind() != "identifier" {
                return None;
            }
            let name = node_text(&parsed.text, target);
            if name.is_empty() {
                return None;
            }
            let value = item.child_by_field_name("value");
            Some((
                item,
                name.to_string(),
                is_component_value(parsed, name, value, bindings),
            ))
        })
        .collect()
}
pub fn collect_local_bindings(parsed: &ParsedFile) -> Bindings {
    let mut bindings = Bindings::default();
    for statement in named_children(parsed.root()) {
        let declaration = if statement.kind() == "export_statement" {
            statement.child_by_field_name("declaration")
        } else {
            Some(statement)
        };
        let Some(declaration) = declaration else {
            continue;
        };
        for (_, name, is_component) in declaration_entries(parsed, declaration, &bindings) {
            bindings.insert(name, is_component);
        }
    }
    bindings
}
