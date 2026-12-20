use tree_sitter::{Node, TreeCursor};

use super::COMMENT_KIND;
use super::strings::{has_interpolation, push_raw_leaf, push_string};
use super::{has_token, is_async_definition, text_of};

const RAW_NAME_KINDS: &[&str] = &["dotted_name", "aliased_import", "relative_import", "wildcard_import"];

pub enum DumpAction<'a> {
    Node(Node<'a>),
    Token(&'static str),
    Prefixed(&'static str, &'a str),
    Close,
}

pub fn dump_statements(text: &str, statements: &[Node<'_>]) -> String {
    let mut out = String::new();
    dump_statements_into(text, statements, &mut out);
    out
}

pub fn dump_statements_into(text: &str, statements: &[Node<'_>], out: &mut String) {
    let Some(&first) = statements.first() else {
        return;
    };
    let mut cursor = first.walk();
    let mut stack = Vec::new();
    for (index, &statement) in statements.iter().enumerate() {
        if index > 0 {
            out.push('\n');
        }
        dump_node_with(text, statement, out, &mut cursor, &mut stack);
    }
}

fn dump_node_with<'a>(
    text: &'a str,
    root: Node<'a>,
    out: &mut String,
    cursor: &mut TreeCursor<'a>,
    stack: &mut Vec<DumpAction<'a>>,
) {
    stack.clear();
    stack.push(DumpAction::Node(root));
    while let Some(action) = stack.pop() {
        match action {
            DumpAction::Token(token) => {
                out.push(' ');
                out.push_str(token);
            }
            DumpAction::Prefixed(prefix, value) => {
                out.push(' ');
                out.push_str(prefix);
                out.push_str(value);
            }
            DumpAction::Close => out.push(')'),
            DumpAction::Node(node) => dump_step(text, node, out, cursor, stack),
        }
    }
}

fn dump_step<'a>(
    text: &'a str,
    node: Node<'a>,
    out: &mut String,
    cursor: &mut TreeCursor<'a>,
    stack: &mut Vec<DumpAction<'a>>,
) {
    match node.kind() {
        COMMENT_KIND => {}
        "parenthesized_expression" => match node.named_child(0) {
            Some(inner) => stack.push(DumpAction::Node(inner)),
            None => out.push_str("()"),
        },
        "identifier" => push_raw_leaf("id", text, node, out),
        "attribute" if push_attribute(text, node, out, stack) => {}
        "keyword_argument" if push_keyword_argument(text, node, out, stack) => {}
        kind if RAW_NAME_KINDS.contains(&kind) => push_raw_leaf(kind, text, node, out),
        "string" if !has_interpolation(node) => push_string(text, node, out),
        _ => push_branch(text, node, out, cursor, stack),
    }
}

fn push_attribute<'a>(text: &'a str, node: Node<'a>, out: &mut String, stack: &mut Vec<DumpAction<'a>>) -> bool {
    let (Some(object), Some(name)) = (
        node.child_by_field_name("object"),
        node.child_by_field_name("attribute"),
    ) else {
        return false;
    };
    out.push_str("(attribute");
    stack.push(DumpAction::Close);
    stack.push(DumpAction::Prefixed("attr:", text_of(text, name)));
    stack.push(DumpAction::Node(object));
    true
}

fn push_keyword_argument<'a>(text: &'a str, node: Node<'a>, out: &mut String, stack: &mut Vec<DumpAction<'a>>) -> bool {
    let (Some(name), Some(value)) = (node.child_by_field_name("name"), node.child_by_field_name("value")) else {
        return false;
    };
    out.push_str("(keyword_argument");
    stack.push(DumpAction::Close);
    stack.push(DumpAction::Node(value));
    stack.push(DumpAction::Prefixed("name:", text_of(text, name)));
    true
}

fn push_branch<'a>(
    text: &'a str,
    node: Node<'a>,
    out: &mut String,
    cursor: &mut TreeCursor<'a>,
    stack: &mut Vec<DumpAction<'a>>,
) {
    let kind = node.kind();
    let marker = marker_token(node, kind);
    if node.child_count() == 0 && marker.is_none() {
        push_raw_leaf(kind, text, node, out);
        return;
    }
    stack.push(DumpAction::Close);
    let actions_start = stack.len();
    push_children(text, node, cursor, stack);
    if stack.len() == actions_start && marker.is_none() {
        stack.pop();
        push_raw_leaf(kind, text, node, out);
        return;
    }
    out.push('(');
    out.push_str(kind);
    if let Some(marker) = marker {
        stack.push(DumpAction::Token(marker));
    }
}

fn push_child_action<'a>(text: &'a str, cursor: &TreeCursor<'a>, stack: &mut Vec<DumpAction<'a>>) {
    let child = cursor.node();
    if matches!(child.kind(), COMMENT_KIND | ";") {
        return;
    }
    if child.is_named() {
        stack.push(DumpAction::Node(child));
    } else if cursor.field_name().is_some() {
        stack.push(DumpAction::Prefixed("op:", text_of(text, child)));
    }
}

fn push_children<'a>(text: &'a str, node: Node<'a>, cursor: &mut TreeCursor<'a>, stack: &mut Vec<DumpAction<'a>>) {
    cursor.reset(node);
    if !cursor.goto_first_child() {
        return;
    }
    let start = stack.len();
    loop {
        push_child_action(text, cursor, stack);
        if !cursor.goto_next_sibling() {
            break;
        }
    }
    stack[start..].reverse();
}

fn marker_token(node: Node<'_>, kind: &str) -> Option<&'static str> {
    if kind == "yield" && has_token(node, "from") {
        return Some("from");
    }
    if matches!(
        kind,
        "function_definition" | "for_statement" | "with_statement" | "for_in_clause"
    ) && is_async_definition(node)
    {
        return Some("async");
    }
    None
}
