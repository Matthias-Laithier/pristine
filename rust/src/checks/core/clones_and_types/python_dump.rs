//! Python statement traversal and canonical AST-equivalent serialization.
//! The Python checks compare `ast.dump` output, where formatting, comments,
//! parentheses, commas, and docstrings do not exist. This module reproduces
//! those equivalence classes on top of `tree-sitter-python`: only named
//! nodes, field-carrying operator tokens, and semantic keywords participate,
//! while structural punctuation is ignored.

use rustc_hash::FxHashSet;
use tree_sitter::Node;

pub const FUNCTION_KIND: &str = "function_definition";
pub const CLASS_KIND: &str = "class_definition";
pub const DECORATED_KIND: &str = "decorated_definition";
pub const BLOCK_KIND: &str = "block";
pub const ASYNC_TOKEN: &str = "async";
pub const COMMENT_KIND: &str = "comment";

pub fn text_of<'a>(text: &'a str, node: Node<'_>) -> &'a str {
    text.get(node.byte_range()).unwrap_or("")
}

pub fn named_children<'a>(node: Node<'a>) -> Vec<Node<'a>> {
    let mut cursor = node.walk();
    node.named_children(&mut cursor).collect()
}

/// Mutual recursion used by the function walker: statement lists owned by a
/// compound statement, traversing `elif`/`else`/`except`/`finally`/`case`
/// wrappers but never expressions.
pub fn nested_statement_blocks<'a>(node: Node<'a>) -> Vec<Node<'a>> {
    fn collect<'a>(node: Node<'a>, out: &mut Vec<Node<'a>>) {
        for child in named_children(node) {
            match child.kind() {
                BLOCK_KIND => out.push(child),
                "elif_clause" | "else_clause" | "except_clause" | "finally_clause" | "case_clause" => {
                    collect(child, out);
                }
                _ => {}
            }
        }
    }
    let mut blocks = Vec::new();
    collect(node, &mut blocks);
    blocks
}

pub fn has_nested_statement_block(node: Node<'_>) -> bool {
    fn contains(node: Node<'_>) -> bool {
        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            match child.kind() {
                BLOCK_KIND => return true,
                "elif_clause" | "else_clause" | "except_clause" | "finally_clause" | "case_clause" => {
                    if contains(child) {
                        return true;
                    }
                }
                _ => {}
            }
        }
        false
    }
    contains(node)
}

pub fn nested_statements<'a>(node: Node<'a>) -> Vec<Node<'a>> {
    let mut statements = Vec::new();
    for block in nested_statement_blocks(node) {
        for statement in statement_nodes(block) {
            statements.push(statement);
        }
    }
    statements
}

/// Direct statements of a block or module, without comments.
pub fn statement_nodes<'a>(block: Node<'a>) -> Vec<Node<'a>> {
    named_children(block)
        .into_iter()
        .filter(|node| node.kind() != COMMENT_KIND)
        .collect()
}

pub fn unwrap_decorated(node: Node<'_>) -> Node<'_> {
    if node.kind() == DECORATED_KIND {
        node.child_by_field_name("definition").unwrap_or(node)
    } else {
        node
    }
}

/// Decorator expressions of a decorated definition, in source order.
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

fn string_prefix(raw: &str) -> String {
    let quote_at = raw.find(|character| character == '\'' || character == '"');
    match quote_at {
        Some(index) => raw[..index].to_ascii_lowercase(),
        None => String::new(),
    }
}

/// True when the statement is a string literal expression statement, matching
/// `ast.get_docstring`.
pub fn is_docstring_statement(text: &str, node: Node<'_>) -> bool {
    let candidate = if node.kind() == "expression_statement" {
        match named_children(node).into_iter().next() {
            Some(inner) => inner,
            None => return false,
        }
    } else {
        node
    };
    match candidate.kind() {
        "docstring" => true,
        "string" => is_str_constant_with(text, candidate),
        "concatenated_string" => named_children(candidate)
            .into_iter()
            .filter(|child| child.kind() == "string")
            .all(|child| is_str_constant_with(text, child)),
        _ => false,
    }
}

fn is_str_constant_with(text: &str, node: Node<'_>) -> bool {
    let raw = text_of(text, node);
    let prefix = string_prefix(raw);
    !prefix.contains('b') && !prefix.contains('f')
}

/// Function body statements with the leading docstring removed.
pub fn body_statements<'a>(text: &str, function: Node<'a>) -> Vec<Node<'a>> {
    let Some(block) = body_block(function) else {
        return Vec::new();
    };
    let mut statements = statement_nodes(block);
    if statements
        .first()
        .is_some_and(|first| is_docstring_statement(text, *first))
    {
        statements.remove(0);
    }
    statements
}

pub fn is_async_definition(node: Node<'_>) -> bool {
    (0..node.child_count()).any(|index| {
        node.child(index)
            .is_some_and(|child| !child.is_named() && child.kind() == ASYNC_TOKEN)
    })
}

pub fn expression_name(text: &str, node: Node<'_>) -> Option<String> {
    match node.kind() {
        "call" => expression_name(text, node.child_by_field_name("function")?),
        "subscript" => expression_name(text, node.child_by_field_name("value")?),
        "attribute" => node
            .child_by_field_name("attribute")
            .map(|name| text_of(text, name).to_string()),
        "identifier" => Some(text_of(text, node).to_string()),
        "type" => node.named_child(0).and_then(|inner| expression_name(text, inner)),
        _ => None,
    }
}

fn class_bases<'a>(class: Node<'a>) -> Vec<Node<'a>> {
    let Some(superclasses) = class.child_by_field_name("superclasses") else {
        return Vec::new();
    };
    named_children(superclasses)
        .into_iter()
        .filter(|base| base.kind() != "keyword_argument")
        .collect()
}

pub fn is_protocol_class(text: &str, class: Node<'_>) -> bool {
    class.kind() == CLASS_KIND
        && class_bases(class)
            .into_iter()
            .any(|base| expression_name(text, base).as_deref() == Some("Protocol"))
}

/// A discovered Python function definition and its decorated wrapper.
#[derive(Clone, Copy)]
pub struct FunctionRef<'a> {
    pub definition: Node<'a>,
    pub wrapper: Option<Node<'a>>,
}

/// Walks statement lists exactly like `defined_functions`: protocol classes
/// are skipped, function bodies are never descended into, and a line filter
/// optionally restricts the results.
pub fn walk_functions<'a>(text: &str, root: Node<'a>, lines: Option<&FxHashSet<usize>>) -> Vec<FunctionRef<'a>> {
    let mut found = Vec::new();
    let mut pending: Vec<Node<'a>> = statement_nodes(root);
    pending.reverse();
    while let Some(node) = pending.pop() {
        let definition = unwrap_decorated(node);
        if definition.kind() == CLASS_KIND && is_protocol_class(text, definition) {
            continue;
        }
        if definition.kind() == FUNCTION_KIND {
            let line = definition.start_position().row + 1;
            if lines.is_none_or(|wanted| wanted.contains(&line)) {
                found.push(FunctionRef {
                    definition,
                    wrapper: (node != definition).then_some(node),
                });
            }
            continue;
        }
        let mut nested = nested_statements(definition);
        nested.reverse();
        pending.extend(nested);
    }
    found
}

/// Parameter counts used by the structural signature header:
/// `posonly:args:vararg:kwonly:kwarg`.
pub fn parameter_counts(parameters: Node<'_>) -> (usize, usize, usize, usize, usize) {
    let (mut posonly, mut args, mut vararg, mut kwonly, mut kwarg) = (0usize, 0usize, 0usize, 0usize, 0usize);
    let mut positional_separator_seen = false;
    let mut star_seen = false;
    let mut kwarg_seen = false;
    for child in named_children(parameters) {
        let kind = child.kind();
        match kind {
            "positional_separator" => positional_separator_seen = true,
            "keyword_separator" => star_seen = true,
            "list_splat_pattern" => {
                vararg = 1;
                star_seen = true;
            }
            "dictionary_splat_pattern" => {
                kwarg = 1;
                kwarg_seen = true;
            }
            "typed_parameter" => {
                let inner = named_children(child).into_iter().next().map(|node| node.kind());
                match inner {
                    Some("list_splat_pattern") => {
                        vararg = 1;
                        star_seen = true;
                    }
                    Some("dictionary_splat_pattern") => {
                        kwarg = 1;
                        kwarg_seen = true;
                    }
                    _ => count_regular(
                        positional_separator_seen,
                        star_seen,
                        kwarg_seen,
                        &mut posonly,
                        &mut args,
                        &mut kwonly,
                    ),
                }
            }
            _ => count_regular(
                positional_separator_seen,
                star_seen,
                kwarg_seen,
                &mut posonly,
                &mut args,
                &mut kwonly,
            ),
        }
    }
    (posonly, args, vararg, kwonly, kwarg)
}

fn count_regular(
    positional_separator_seen: bool,
    star_seen: bool,
    kwarg_seen: bool,
    posonly: &mut usize,
    args: &mut usize,
    kwonly: &mut usize,
) {
    if kwarg_seen {
        return;
    }
    if !positional_separator_seen {
        *posonly += 1;
    } else if star_seen {
        *kwonly += 1;
    } else {
        *args += 1;
    }
}

/// Default expressions of a function or lambda, in source order.
pub fn default_expressions<'a>(parameters: Node<'a>) -> Vec<Node<'a>> {
    named_children(parameters)
        .into_iter()
        .filter(|child| matches!(child.kind(), "default_parameter" | "typed_default_parameter"))
        .filter_map(|child| child.child_by_field_name("value"))
        .collect()
}

pub fn signature_header(node: Node<'_>) -> String {
    let counts = node
        .child_by_field_name("parameters")
        .map(parameter_counts)
        .unwrap_or((0, 0, 0, 0, 0));
    let kind = if is_async_definition(node) { "async" } else { "sync" };
    format!(
        "{kind}:{}:{}:{}:{}:{}",
        counts.0, counts.1, counts.2, counts.3, counts.4
    )
}

/// Parameter names in `ast.arguments` order: positional (posonly then
/// regular), then vararg, then keyword-only, then kwarg.
pub fn parameter_names(text: &str, function: Node<'_>) -> Vec<String> {
    let Some(parameters) = function.child_by_field_name("parameters") else {
        return Vec::new();
    };
    let mut names = Vec::new();
    for child in named_children(parameters) {
        if matches!(child.kind(), "positional_separator" | "keyword_separator") {
            continue;
        }
        if let Some(name) = parameter_name_in(text, child) {
            names.push(name);
        }
    }
    names
}

fn parameter_name_in(text: &str, node: Node<'_>) -> Option<String> {
    match node.kind() {
        "identifier" => Some(text_of(text, node).to_string()),
        "default_parameter" | "typed_default_parameter" => node
            .child_by_field_name("name")
            .map(|name| text_of(text, name).to_string()),
        "typed_parameter" => named_children(node)
            .into_iter()
            .find(|child| {
                matches!(
                    child.kind(),
                    "identifier" | "list_splat_pattern" | "dictionary_splat_pattern"
                )
            })
            .and_then(|inner| parameter_name_in(text, inner)),
        "list_splat_pattern" | "dictionary_splat_pattern" => named_children(node)
            .into_iter()
            .find(|child| child.kind() == "identifier")
            .map(|name| text_of(text, name).to_string()),
        _ => None,
    }
}

pub fn has_token(node: Node<'_>, token: &str) -> bool {
    (0..node.child_count()).any(|index| {
        node.child(index)
            .is_some_and(|child| !child.is_named() && child.kind() == token)
    })
}

/// `"\n".join(ast.dump(statement) for statement in statements)`.
pub fn dump_statements(text: &str, statements: &[Node<'_>]) -> String {
    let mut out = String::new();
    for (index, statement) in statements.iter().enumerate() {
        if index > 0 {
            out.push('\n');
        }
        dump_node(text, *statement, &mut out);
    }
    out
}

pub enum DumpAction<'a> {
    Node(Node<'a>),
    Token(String),
    Close,
}

pub fn dump_node(text: &str, root: Node<'_>, out: &mut String) {
    let mut stack: Vec<DumpAction<'_>> = vec![DumpAction::Node(root)];
    while let Some(action) = stack.pop() {
        match action {
            DumpAction::Token(token) => {
                out.push(' ');
                out.push_str(&token);
            }
            DumpAction::Close => out.push(')'),
            DumpAction::Node(node) => dump_step(text, node, out, &mut stack),
        }
    }
}

fn dump_step<'a>(text: &str, node: Node<'a>, out: &mut String, stack: &mut Vec<DumpAction<'a>>) {
    let kind = node.kind();
    if kind == COMMENT_KIND {
        return;
    }
    if kind == "parenthesized_expression" {
        if node.named_child_count() == 0 {
            out.push_str("()");
        } else if let Some(inner) = node.named_child(0) {
            stack.push(DumpAction::Node(inner));
        } else {
            out.push_str("()");
        }
        return;
    }
    if kind == "identifier" {
        out.push_str("(id:");
        out.push_str(text_of(text, node));
        out.push(')');
        return;
    }
    if kind == "attribute"
        && let (Some(object), Some(name)) = (
            node.child_by_field_name("object"),
            node.child_by_field_name("attribute"),
        )
    {
        out.push_str("(attribute");
        stack.push(DumpAction::Close);
        stack.push(DumpAction::Token(format!("attr:{}", text_of(text, name))));
        stack.push(DumpAction::Node(object));
        return;
    }
    if kind == "keyword_argument"
        && let (Some(name), Some(value)) = (node.child_by_field_name("name"), node.child_by_field_name("value"))
    {
        out.push_str("(keyword_argument");
        stack.push(DumpAction::Close);
        stack.push(DumpAction::Node(value));
        stack.push(DumpAction::Token(format!("name:{}", text_of(text, name))));
        return;
    }
    if matches!(
        kind,
        "dotted_name" | "aliased_import" | "relative_import" | "wildcard_import"
    ) {
        out.push('(');
        out.push_str(kind);
        out.push(':');
        out.push_str(text_of(text, node));
        out.push(')');
        return;
    }
    if kind == "string" && !has_interpolation(node) {
        push_string(text, node, out);
        return;
    }
    let marker = marker_token(text, node, kind);
    stack.push(DumpAction::Close);
    let actions_start = stack.len();
    for index in (0..node.child_count()).rev() {
        let Some(child) = node.child(index) else {
            continue;
        };
        if child.kind() == COMMENT_KIND || child.kind() == ";" {
            continue;
        }
        if child.is_named() {
            stack.push(DumpAction::Node(child));
        } else if node.field_name_for_child(index as u32).is_some() {
            stack.push(DumpAction::Token(format!("op:{}", text_of(text, child))));
        }
    }
    if stack.len() == actions_start && marker.is_none() {
        stack.pop();
        out.push('(');
        out.push_str(kind);
        out.push(':');
        out.push_str(text_of(text, node));
        out.push(')');
        return;
    }
    out.push('(');
    out.push_str(kind);
    if let Some(marker) = marker {
        stack.push(DumpAction::Token(marker.to_string()));
    }
}

fn marker_token(_text: &str, node: Node<'_>, kind: &str) -> Option<&'static str> {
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

fn has_interpolation(node: Node<'_>) -> bool {
    let mut cursor = node.walk();
    node.named_children(&mut cursor)
        .any(|child| matches!(child.kind(), "interpolation" | "format_expression"))
}

/// Constant-string token with quote style and prefixes normalized, or `None`
/// when the string is an f-string and must be serialized structurally.
pub fn string_token(text: &str, node: Node<'_>) -> Option<String> {
    if has_interpolation(node) {
        return None;
    }
    let raw = text_of(text, node);
    let Some(quote_at) = raw.find(|character| character == '\'' || character == '"') else {
        return Some(format!("(string:{raw})"));
    };
    let quote = raw.as_bytes()[quote_at];
    let triple = raw.as_bytes().get(quote_at + 1) == Some(&quote) && raw.as_bytes().get(quote_at + 2) == Some(&quote);
    let delimiter = if triple { 3 } else { 1 };
    let prefix = raw[..quote_at].to_ascii_lowercase();
    let end = raw.len().saturating_sub(delimiter);
    let content = if end > quote_at + delimiter {
        &raw[quote_at + delimiter..end]
    } else {
        ""
    };
    let marker = if prefix.contains('b') { "b" } else { "" };
    Some(format!("(string:{marker}:{content})"))
}

fn push_string(text: &str, node: Node<'_>, out: &mut String) {
    match string_token(text, node) {
        Some(token) => out.push_str(&token),
        None => {
            let kind = node.kind();
            out.push('(');
            out.push_str(kind);
            let mut cursor = node.walk();
            for child in node.named_children(&mut cursor) {
                dump_node(text, child, out);
            }
            out.push(')');
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::syntax::Language;
    use crate::syntax::parse_tree;

    fn parse(text: &str) -> tree_sitter::Tree {
        parse_tree(Language::Python, text.as_bytes()).expect("python parse")
    }

    fn dump_source(text: &str) -> String {
        let tree = parse(text);
        let statements = statement_nodes(tree.root_node());
        dump_statements(text, &statements)
    }

    #[test]
    fn comments_and_layout_do_not_change_the_dump() {
        let plain = dump_source("x = a + b\n");
        let noisy = dump_source("x = (a) + b  # note\n");
        assert_eq!(plain, noisy);
        assert_eq!(dump_source("x = 'a'\n"), dump_source("x = \"a\"\n"));
    }

    #[test]
    fn identifiers_operators_and_literals_stay_significant() {
        assert_ne!(dump_source("x = a + b\n"), dump_source("x = a - b\n"));
        assert_ne!(dump_source("x = a + b\n"), dump_source("y = a + b\n"));
        assert_ne!(dump_source("x = 1\n"), dump_source("x = 2\n"));
        assert_ne!(dump_source("x = a.b\n"), dump_source("x = a.c\n"));
    }

    #[test]
    fn docstrings_and_async_markers_are_detected() {
        let tree = parse("async def f():\n    \"\"\"Doc.\"\"\"\n    return 1\n");
        let function = named_children(tree.root_node()).into_iter().next().expect("function");
        let statements = body_statements("async def f():\n    \"\"\"Doc.\"\"\"\n    return 1\n", function);
        assert_eq!(statements.len(), 1);
        assert!(is_async_definition(function));
        assert_eq!(signature_header(function), "async:0:0:0:0:0");
        let plain = parse("def f(a, /, b, *args, c, **kw):\n    return 1\n");
        let plain_function = named_children(plain.root_node()).into_iter().next().expect("function");
        assert_eq!(signature_header(plain_function), "sync:1:1:1:1:1");
    }

    #[test]
    fn protocols_and_nested_blocks_are_walked_like_defined_functions() {
        let text = "class A(Protocol):\n    def m(self):\n        pass\n\nif flag:\n    def g():\n        pass\n";
        let tree = parse(text);
        let found = walk_functions(text, tree.root_node(), None);
        let names: Vec<String> = found
            .iter()
            .map(|function| text_of(text, function.definition.child_by_field_name("name").expect("name")).to_string())
            .collect();
        assert_eq!(names, vec!["g".to_string()]);
    }
}
