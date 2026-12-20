use tree_sitter::Node;

mod functions;
mod params;
mod serialize;
mod strings;

pub use functions::{FunctionRef, body_statements, is_docstring_statement, is_protocol_class, walk_functions};
pub use params::{default_expressions, parameter_names, signature_header};
pub use serialize::{dump_statements, dump_statements_into};
pub use strings::push_string_token;

pub const FUNCTION_KIND: &str = "function_definition";
pub const CLASS_KIND: &str = "class_definition";
pub const DECORATED_KIND: &str = "decorated_definition";
pub const BLOCK_KIND: &str = "block";
pub const COMMENT_KIND: &str = "comment";

const ASYNC_TOKEN: &str = "async";

pub fn text_of<'a>(text: &'a str, node: Node<'_>) -> &'a str {
    text.get(node.byte_range()).unwrap_or("")
}

pub fn named_children<'a>(node: Node<'a>) -> Vec<Node<'a>> {
    let mut children = Vec::new();
    for_each_named_child(node, |child| children.push(child));
    children
}

pub fn for_each_named_child<'a>(node: Node<'a>, mut visit: impl FnMut(Node<'a>)) {
    let mut cursor = node.walk();
    if !cursor.goto_first_child() {
        return;
    }
    loop {
        let child = cursor.node();
        if child.is_named() {
            visit(child);
        }
        if !cursor.goto_next_sibling() {
            break;
        }
    }
}

pub fn for_each_child<'a>(node: Node<'a>, mut visit: impl FnMut(Node<'a>, Option<&'a str>)) {
    let mut cursor = node.walk();
    if !cursor.goto_first_child() {
        return;
    }
    loop {
        let field = cursor.field_name();
        visit(cursor.node(), field);
        if !cursor.goto_next_sibling() {
            break;
        }
    }
}

pub fn statement_nodes<'a>(block: Node<'a>) -> Vec<Node<'a>> {
    named_children(block)
        .into_iter()
        .filter(|node| node.kind() != COMMENT_KIND)
        .collect()
}

fn nested_statement_blocks<'a>(node: Node<'a>) -> Vec<Node<'a>> {
    let mut blocks = Vec::new();
    collect_statement_blocks(node, &mut blocks);
    blocks
}

fn collect_statement_blocks<'a>(node: Node<'a>, out: &mut Vec<Node<'a>>) {
    for_each_named_child(node, |child| match child.kind() {
        BLOCK_KIND => out.push(child),
        "elif_clause" | "else_clause" | "except_clause" | "finally_clause" | "case_clause" => {
            collect_statement_blocks(child, out);
        }
        _ => {}
    });
}

pub(super) fn nested_statements<'a>(node: Node<'a>) -> Vec<Node<'a>> {
    let mut statements = Vec::new();
    for block in nested_statement_blocks(node) {
        statements.extend(statement_nodes(block));
    }
    statements
}

pub fn has_nested_statement_block(node: Node<'_>) -> bool {
    let mut holds = false;
    for_each_child(node, |child, _| {
        holds |= child.is_named()
            && (child.kind() == BLOCK_KIND
                || (matches!(
                    child.kind(),
                    "elif_clause" | "else_clause" | "except_clause" | "finally_clause" | "case_clause"
                ) && has_nested_statement_block(child)));
    });
    holds
}

pub fn unwrap_decorated(node: Node<'_>) -> Node<'_> {
    if node.kind() == DECORATED_KIND {
        node.child_by_field_name("definition").unwrap_or(node)
    } else {
        node
    }
}

pub fn decorator_expressions<'a>(wrapper: Node<'a>) -> Vec<Node<'a>> {
    if wrapper.kind() != DECORATED_KIND {
        return Vec::new();
    }
    named_children(wrapper)
        .into_iter()
        .filter(|child| child.kind() == "decorator")
        .filter_map(|decorator| named_children(decorator).into_iter().next())
        .collect()
}

pub fn body_block(function: Node<'_>) -> Option<Node<'_>> {
    function.child_by_field_name("body")
}

pub fn has_token(node: Node<'_>, token: &str) -> bool {
    (0..node.child_count()).any(|index| {
        node.child(index)
            .is_some_and(|child| !child.is_named() && child.kind() == token)
    })
}

pub(super) fn is_async_definition(node: Node<'_>) -> bool {
    has_token(node, ASYNC_TOKEN)
}

pub fn expression_name(text: &str, node: Node<'_>) -> Option<String> {
    match node.kind() {
        "call" => expression_name(text, node.child_by_field_name("function")?),
        "subscript" => expression_name(text, node.child_by_field_name("value")?),
        "attribute" => node
            .child_by_field_name("attribute")
            .map(|name| text_of(text, name).to_string()),
        "identifier" => Some(text_of(text, node).to_string()),
        "type" | "generic_type" => node.named_child(0).and_then(|inner| expression_name(text, inner)),
        "member_type" => named_children(node)
            .into_iter()
            .next_back()
            .and_then(|member| expression_name(text, member)),
        "dotted_name" => text_of(text, node).rsplit('.').next().map(str::to_string),
        _ => None,
    }
}
