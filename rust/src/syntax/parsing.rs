use std::borrow::Cow;
use std::sync::LazyLock;

use regex::{Captures, Regex};
use tree_sitter::Node;

use super::{
    ASYNC_KINDS, COMMENT_KINDS, DOCSTRING_CONTAINERS, DOCUMENTATION_PREFIXES, FUNCTION_KINDS, Language,
    children_by_field, named_children, named_subtree,
};
pub use super::{CommentText, FunctionSpan, ParsedFile, line_of, node_text};

pub const MODULE_WRAPPER_FIELDS: &[(&str, &str)] = &[
    ("export_statement", "declaration"),
    ("decorated_definition", "definition"),
];
pub const HOC_WRAPPERS: &[&str] = &["memo", "React.memo", "forwardRef", "React.forwardRef"];
pub const JSX_KINDS: &[&str] = &["jsx_element", "jsx_self_closing_element", "jsx_fragment"];
pub const MODULE_EXPRESSION_KIND: &str = "expression_statement";
pub const ASYNC_KEYWORD: &str = "async";

static EXPORT_TYPE_STAR: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?m)^([ \t]*export[ \t]+)type([ \t]+\*)").expect("valid export normalization regex"));
static TYPEOF_IMPORT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"\btypeof[ \t]+import[ \t]*\([ \t]*(?:"(?:\\.|[^\\'"\n])*"|'(?:\\.|[^\\'"\n])*')[ \t]*\)"#)
        .expect("valid typeof import normalization regex")
});
static LAZY_IMPORT_PATTERN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\blazy\s+(?:import|from)\b").expect("valid lazy import regex"));
static TYPEOF_STUB: &str = "typeof _";

pub trait RootSource {
    fn root_node(&self) -> Node<'_>;
}

impl RootSource for ParsedFile {
    fn root_node(&self) -> Node<'_> {
        self.root()
    }
}

impl RootSource for Node<'_> {
    fn root_node(&self) -> Node<'_> {
        *self
    }
}

pub fn root_of(source: &impl RootSource) -> Node<'_> {
    source.root_node()
}

pub fn parse_file(path: String, text: String, language: Language, is_test: bool) -> Result<ParsedFile, String> {
    ParsedFile::parse(path, language, text, is_test)
}

pub fn parser_bytes<'a>(text: &'a str, language: Language, source_bytes: Option<&'a [u8]>) -> Cow<'a, [u8]> {
    let original = source_bytes.unwrap_or(text.as_bytes());
    if language != Language::Python || !text.contains("lazy") || !LAZY_IMPORT_PATTERN.is_match(text) {
        return Cow::Borrowed(original);
    }
    let positions = lazy_keyword_positions(text);
    if positions.is_empty() {
        return Cow::Borrowed(original);
    }
    let mut output = Vec::with_capacity(text.len());
    let mut cursor = 0;
    for position in positions {
        output.extend_from_slice(&text.as_bytes()[cursor..position]);
        output.extend_from_slice(b"    ");
        cursor = position + 4;
    }
    output.extend_from_slice(&text.as_bytes()[cursor..]);
    Cow::Owned(output)
}

pub fn lazy_keyword_positions(text: &str) -> Vec<usize> {
    let bytes = text.as_bytes();
    let mut positions = Vec::new();
    let mut cursor = 0;
    let mut statement_start = true;
    let mut line_start = true;
    let mut line_indent_start = 0;
    let mut brackets = Vec::new();
    let mut indents = vec![(0usize, 0usize)];
    while cursor < bytes.len() {
        let byte = bytes[cursor];
        if line_start && !matches!(byte, b' ' | b'\t' | 0x0c | b'#' | b'\r' | b'\n') {
            if brackets.is_empty() && !valid_indentation(&bytes[line_indent_start..cursor], &mut indents) {
                return Vec::new();
            }
            line_start = false;
        }
        match byte {
            b' ' | b'\t' | 0x0c => cursor += 1,
            b'#' => {
                cursor = skip_line(bytes, cursor);
            }
            b'\r' | b'\n' => {
                cursor = skip_newline(bytes, cursor);
                statement_start = true;
                line_start = true;
                line_indent_start = cursor;
            }
            b'\\' if matches!(bytes.get(cursor + 1), Some(b'\r' | b'\n')) => {
                cursor = skip_newline(bytes, cursor + 1);
            }
            b'(' | b'[' | b'{' => {
                brackets.push(byte);
                cursor += 1;
                statement_start = false;
            }
            b')' | b']' | b'}' => {
                let expected = match byte {
                    b')' => b'(',
                    b']' => b'[',
                    _ => b'{',
                };
                if brackets.pop() != Some(expected) {
                    return Vec::new();
                }
                cursor += 1;
                statement_start = false;
            }
            b';' => {
                cursor += 1;
                statement_start = true;
            }
            b'\'' | b'"' => {
                let Some(end) = skip_string(bytes, cursor) else {
                    return Vec::new();
                };
                cursor = end;
                statement_start = false;
            }
            byte if is_identifier_start(byte) => {
                let start = cursor;
                cursor += 1;
                while cursor < bytes.len() && is_identifier_continue(bytes[cursor]) {
                    cursor += 1;
                }
                if statement_start && &text[start..cursor] == "lazy" {
                    let next = skip_horizontal_space(bytes, cursor);
                    if next > cursor && lazy_import_keyword(text, bytes, next).is_some() {
                        positions.push(start);
                    }
                }
                statement_start = false;
            }
            _ => {
                cursor += 1;
                statement_start = false;
            }
        }
    }
    if brackets.is_empty() { positions } else { Vec::new() }
}

fn valid_indentation(whitespace: &[u8], indents: &mut Vec<(usize, usize)>) -> bool {
    let mut column = 0usize;
    let mut alternate = 0usize;
    for &byte in whitespace {
        match byte {
            b' ' => {
                column += 1;
                alternate += 1;
            }
            b'\t' => {
                column = (column / 8 + 1) * 8;
                alternate += 1;
            }
            0x0c => {
                column = 0;
                alternate = 0;
            }
            _ => {}
        }
    }
    let mut dedented = false;
    while column < indents.last().expect("root indentation").0 {
        indents.pop();
        dedented = true;
    }
    let &(current, current_alternate) = indents.last().expect("root indentation");
    if column > current {
        if dedented {
            return false;
        }
        indents.push((column, alternate));
        return true;
    }
    column == current && alternate == current_alternate
}

fn lazy_import_keyword(text: &str, bytes: &[u8], start: usize) -> Option<usize> {
    if !is_identifier_start(*bytes.get(start)?) {
        return None;
    }
    let mut end = start + 1;
    while end < bytes.len() && is_identifier_continue(bytes[end]) {
        end += 1;
    }
    match &text[start..end] {
        "import" | "from" => Some(end),
        _ => None,
    }
}

fn skip_horizontal_space(bytes: &[u8], mut cursor: usize) -> usize {
    while cursor < bytes.len() && matches!(bytes[cursor], b' ' | b'\t' | 0x0c) {
        cursor += 1;
    }
    cursor
}

fn skip_line(bytes: &[u8], mut cursor: usize) -> usize {
    while cursor < bytes.len() && !matches!(bytes[cursor], b'\r' | b'\n') {
        cursor += 1;
    }
    cursor
}

fn skip_newline(bytes: &[u8], cursor: usize) -> usize {
    if bytes[cursor] == b'\r' && bytes.get(cursor + 1) == Some(&b'\n') {
        cursor + 2
    } else {
        cursor + 1
    }
}

fn skip_string(bytes: &[u8], start: usize) -> Option<usize> {
    let quote = bytes[start];
    let triple = bytes.get(start + 1) == Some(&quote) && bytes.get(start + 2) == Some(&quote);
    let delimiter = if triple { 3 } else { 1 };
    let mut cursor = start + delimiter;
    while cursor < bytes.len() {
        if bytes[cursor] == b'\\' {
            cursor += 1;
            if cursor < bytes.len() {
                cursor = if bytes[cursor] == b'\r' && bytes.get(cursor + 1) == Some(&b'\n') {
                    cursor + 2
                } else {
                    cursor + 1
                };
            }
            continue;
        }
        if triple && bytes[cursor] == quote {
            if bytes.get(cursor + 1) == Some(&quote) && bytes.get(cursor + 2) == Some(&quote) {
                return Some(cursor + 3);
            }
            cursor += 1;
            continue;
        }
        if !triple && bytes[cursor] == quote {
            return Some(cursor + 1);
        }
        if !triple && matches!(bytes[cursor], b'\r' | b'\n') {
            return None;
        }
        cursor += 1;
    }
    None
}

fn is_identifier_start(byte: u8) -> bool {
    byte == b'_' || byte.is_ascii_alphabetic()
}

fn is_identifier_continue(byte: u8) -> bool {
    byte == b'_' || byte.is_ascii_alphanumeric()
}

pub fn normalized_script_bytes(text: &str, language: Language) -> Option<Vec<u8>> {
    if !matches!(language, Language::TypeScript | Language::Tsx) {
        return None;
    }
    let mut output = Cow::Borrowed(text);
    if text.contains("export") && text.contains('*') {
        output = Cow::Owned(
            EXPORT_TYPE_STAR
                .replace_all(output.as_ref(), |captures: &Captures<'_>| {
                    format!("{}    {}", &captures[1], &captures[2])
                })
                .into_owned(),
        );
    }
    if output.contains("typeof") && output.contains("import") {
        output = Cow::Owned(
            TYPEOF_IMPORT
                .replace_all(output.as_ref(), |captures: &Captures<'_>| {
                    let length = captures[0].len();
                    let mut replacement = String::with_capacity(length);
                    replacement.push_str(TYPEOF_STUB);
                    replacement.extend(std::iter::repeat_n(' ', length - TYPEOF_STUB.len()));
                    replacement
                })
                .into_owned(),
        );
    }
    if language == Language::Tsx && output.contains('&') {
        output = Cow::Owned(normalize_jsx_amps(output.as_ref()));
    }
    (output.as_ref() != text).then(|| output.into_owned().into_bytes())
}

fn normalize_jsx_amps(text: &str) -> String {
    let mut output = text.as_bytes().to_vec();
    for quote in *b"\"'" {
        while let Some(position) = find_jsx_amp(&output, quote) {
            output[position] = b'_';
        }
    }
    String::from_utf8(output).expect("ASCII entity normalization preserves UTF-8")
}

fn find_jsx_amp(bytes: &[u8], quote: u8) -> Option<usize> {
    for equal in 0..bytes.len() {
        if bytes[equal] != b'=' {
            continue;
        }
        let mut cursor = skip_horizontal_space(bytes, equal + 1);
        if bytes.get(cursor) != Some(&quote) {
            continue;
        }
        cursor += 1;
        while cursor < bytes.len() {
            if bytes[cursor] == quote || bytes[cursor] == b'\n' {
                break;
            }
            if bytes[cursor] == b'&' && bytes.get(cursor + 1).is_some_and(u8::is_ascii_alphabetic) {
                let mut end = cursor + 2;
                while end < bytes.len() && bytes[end].is_ascii_alphanumeric() {
                    end += 1;
                }
                let mut lookahead = end;
                let mut blocked = false;
                while lookahead < bytes.len() {
                    match bytes[lookahead] {
                        byte if byte == quote || byte == b'&' => return Some(cursor),
                        b';' => break,
                        b'\n' => {
                            blocked = true;
                            break;
                        }
                        _ => lookahead += 1,
                    }
                }
                if blocked || lookahead == bytes.len() {
                    break;
                }
                cursor = end;
                continue;
            }
            cursor += 1;
        }
    }
    None
}

pub fn subtree_nodes<'a>(source: Node<'a>) -> Vec<Node<'a>> {
    named_subtree(source)
}

pub fn all_nodes(source: &ParsedFile) -> Vec<Node<'_>> {
    source.all_named_nodes()
}

pub fn typed_nodes<'a>(source: &'a ParsedFile, kinds: &[&str]) -> Vec<Node<'a>> {
    source.nodes_of(kinds)
}

pub fn typed_subtree_nodes<'a>(source: Node<'a>, kinds: &[&str]) -> Vec<Node<'a>> {
    subtree_nodes(source)
        .into_iter()
        .filter(|node| kinds.contains(&node.kind()))
        .collect()
}

pub fn unwrapped<'a>(mut node: Node<'a>) -> Node<'a> {
    loop {
        let field = match node.kind() {
            "export_statement" => "declaration",
            "decorated_definition" => "definition",
            _ => return node,
        };
        let Some(inner) = node.child_by_field_name(field) else {
            return node;
        };
        node = inner;
    }
}

pub fn module_statements<'a>(root: Node<'a>) -> Vec<Node<'a>> {
    let mut statements = Vec::new();
    for raw in named_children(root) {
        let statement = unwrapped(raw);
        if statement.kind() == MODULE_EXPRESSION_KIND {
            statements.extend(named_children(statement));
        } else {
            statements.push(statement);
        }
    }
    statements
}

pub fn top_level_statements(source: &ParsedFile) -> Vec<Node<'_>> {
    module_statements(source.root())
}

pub fn compact_str(text: &str) -> Cow<'_, str> {
    if text.bytes().any(|byte| matches!(byte, b' ' | b'\n' | b'\t' | b'\r')) {
        Cow::Owned(text.split_whitespace().collect())
    } else {
        Cow::Borrowed(text)
    }
}

pub fn compact_text<'a>(text: &'a str, node: Option<Node<'_>>) -> Cow<'a, str> {
    compact_str(node.map(|found| node_text(text, found)).unwrap_or(""))
}

pub fn function_name<'a>(text: &'a str, node: Node<'_>) -> &'a str {
    node.child_by_field_name("name")
        .map(|found| node_text(text, found))
        .filter(|name| !name.is_empty())
        .or_else(|| {
            node.parent()
                .and_then(|parent| parent.child_by_field_name("name"))
                .map(|found| node_text(text, found))
                .filter(|name| !name.is_empty())
        })
        .unwrap_or("<anonymous>")
}

pub fn is_async(node: Node<'_>) -> bool {
    ASYNC_KINDS.contains(&node.kind())
        && (0..node.child_count().min(2))
            .any(|index| node.child(index).is_some_and(|child| child.kind() == ASYNC_KEYWORD))
}

fn docstring_container<'a>(node: Node<'a>) -> Option<Node<'a>> {
    if !matches!(node.kind(), "docstring" | "string") {
        return None;
    }
    let parent = node.parent()?;
    let container = if parent.kind() == MODULE_EXPRESSION_KIND {
        parent.parent()?
    } else {
        parent
    };
    if !DOCSTRING_CONTAINERS.contains(&container.kind()) || container.named_child_count() == 0 {
        return None;
    }
    let first = container.named_child(0)?;
    let candidate = if first.kind() == MODULE_EXPRESSION_KIND {
        if first.named_child_count() != 1 {
            return None;
        }
        first.named_child(0)?
    } else {
        first
    };
    (candidate == node).then_some(container)
}

pub fn is_first_docstring(node: Node<'_>) -> bool {
    docstring_container(node).is_some()
}

pub fn is_docstring(node: Node<'_>) -> bool {
    docstring_container(node).is_some()
}

fn first_docstring<'a>(container: Node<'a>) -> Option<Node<'a>> {
    if container.named_child_count() == 0 {
        return None;
    }
    let first = container.named_child(0)?;
    let candidate = if first.kind() == MODULE_EXPRESSION_KIND {
        if first.named_child_count() != 1 {
            return None;
        }
        first.named_child(0)?
    } else {
        first
    };
    is_docstring(candidate).then_some(candidate)
}

pub fn function_span(text: &str, node: Node<'_>) -> FunctionSpan {
    FunctionSpan {
        name: function_name(text, node).to_string(),
        start_line: line_of(node),
        end_line: node.end_position().row + 1,
    }
}

pub fn comment_text(text: &str, node: Node<'_>) -> CommentText {
    let value = node_text(text, node);
    let is_documentation = !COMMENT_KINDS.contains(&node.kind())
        || DOCUMENTATION_PREFIXES
            .iter()
            .any(|prefix| value.trim_start().starts_with(prefix));
    CommentText {
        line: line_of(node),
        text: value.to_string(),
        is_documentation,
    }
}

fn hoc_call_parent<'a>(text: &str, holder: Node<'a>) -> Option<Node<'a>> {
    if holder.kind() != "arguments" {
        return None;
    }
    let call = holder.parent()?;
    if call.kind() != "call_expression" {
        return None;
    }
    let function = call.child_by_field_name("function")?;
    HOC_WRAPPERS
        .contains(&node_text(text, function))
        .then(|| call.parent())
        .flatten()
}

pub fn script_function_name<'a>(text: &'a str, node: Node<'_>) -> Option<&'a str> {
    if matches!(node.kind(), "function_declaration" | "function_expression")
        && let Some(declared) = node.child_by_field_name("name")
    {
        return Some(node_text(text, declared));
    }
    let mut holder = node.parent();
    while let Some(current) = holder {
        let wrapped = if current.kind() == "parenthesized_expression" {
            current.parent()
        } else {
            hoc_call_parent(text, current)
        };
        let Some(parent) = wrapped else {
            break;
        };
        holder = Some(parent);
    }
    let target = holder
        .filter(|current| current.kind() == "variable_declarator")
        .and_then(|current| current.child_by_field_name("name"))?;
    (target.kind() == "identifier").then(|| node_text(text, target))
}

pub fn owned_nodes<'a>(scope: Node<'a>, stop_kinds: &[&str]) -> Vec<Node<'a>> {
    let mut pending = named_children(scope);
    pending.reverse();
    let mut output = Vec::new();
    while let Some(node) = pending.pop() {
        if stop_kinds.contains(&node.kind()) {
            continue;
        }
        output.push(node);
        let mut children = named_children(node);
        children.reverse();
        pending.extend(children);
    }
    output
}

pub fn returns_jsx(function: Node<'_>) -> bool {
    let Some(body) = function.child_by_field_name("body") else {
        return false;
    };
    let mut pending = vec![body];
    while let Some(current) = pending.pop() {
        if JSX_KINDS.contains(&current.kind()) {
            return true;
        }
        if (current == body || !FUNCTION_KINDS.contains(&current.kind())) && current.named_child_count() > 0 {
            pending.extend(named_children(current));
        }
    }
    false
}

impl ParsedFile {
    pub fn top_level_statements(&self) -> Vec<Node<'_>> {
        top_level_statements(self)
    }

    pub fn compact_text<'a>(&'a self, node: Option<Node<'_>>) -> Cow<'a, str> {
        compact_text(&self.text, node)
    }

    pub fn function_name<'a>(&'a self, node: Node<'_>) -> &'a str {
        function_name(&self.text, node)
    }

    pub fn script_function_name<'a>(&'a self, node: Node<'_>) -> Option<&'a str> {
        script_function_name(&self.text, node)
    }

    pub fn function_span(&self, node: Node<'_>) -> FunctionSpan {
        function_span(&self.text, node)
    }

    pub fn comment_text(&self, node: Node<'_>) -> CommentText {
        comment_text(&self.text, node)
    }

    pub fn comments(&self) -> Vec<CommentText> {
        let mut items: Vec<_> = self
            .nodes_of(COMMENT_KINDS)
            .into_iter()
            .map(|node| self.comment_text(node))
            .collect();
        if self.language == Language::Python {
            for container in self.nodes_of(DOCSTRING_CONTAINERS) {
                if let Some(node) = first_docstring(container) {
                    items.push(CommentText {
                        line: line_of(node),
                        text: self.node_text(node).to_string(),
                        is_documentation: true,
                    });
                }
            }
        }
        if items.len() > 1 {
            items.sort_by_key(|comment| comment.line);
        }
        items
    }

    pub fn child_nodes_by_field<'a>(&'a self, node: Node<'a>, field: &str) -> Vec<Node<'a>> {
        children_by_field(node, field)
    }
}
