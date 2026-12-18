use tree_sitter::Node;

use crate::reports::outcomes::RustImport;
use crate::syntax::node_text;

const NON_TEST_ATTRIBUTES: &[&str] = &["cfg_attr(", "doc(", "allow(", "warn(", "deny(", "expect("];

pub(super) fn previous_attributes<'a>(node: Node<'a>) -> impl Iterator<Item = Node<'a>> {
    std::iter::successors(node.prev_named_sibling(), |previous| previous.prev_named_sibling())
        .take_while(|previous| matches!(previous.kind(), "attribute_item" | "inner_attribute_item"))
}

fn path_literal(raw: &str) -> Option<String> {
    let raw = raw.trim();
    if raw.starts_with('r') {
        return raw_path_literal(raw);
    }
    let inner = raw.strip_prefix('"')?.strip_suffix('"')?;
    Some(unescape_path(inner))
}

fn raw_path_literal(raw: &str) -> Option<String> {
    let rest = raw.strip_prefix('r')?;
    let hashes = rest.bytes().take_while(|byte| *byte == b'#').count();
    let rest = rest.get(hashes..)?.strip_prefix('"')?;
    let terminator = format!("\"{}", "#".repeat(hashes));
    rest.strip_suffix(&terminator).map(str::to_string)
}

fn unescape_path(inner: &str) -> String {
    if !inner.contains('\\') {
        return inner.to_string();
    }
    let mut output = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(character) = chars.next() {
        if character != '\\' {
            output.push(character);
            continue;
        }
        match chars.next() {
            Some('\\') => output.push('\\'),
            Some('"') => output.push('"'),
            Some(other) => {
                output.push('\\');
                output.push(other);
            }
            None => output.push('\\'),
        }
    }
    output
}

fn attribute_inner(attribute: &str) -> Option<&str> {
    let attribute = attribute.trim();
    attribute
        .strip_prefix("#[")
        .or_else(|| attribute.strip_prefix('['))?
        .strip_suffix(']')
}

pub(super) fn path_attribute(node: Node<'_>, text: &str) -> Option<String> {
    let inner = attribute_inner(node_text(text, node))?;
    let (name, value) = inner.split_once('=')?;
    if name.trim() != "path" {
        return None;
    }
    path_literal(value)
}

pub(super) fn preceded_by_path_attribute(node: Node<'_>, text: &str) -> Option<String> {
    previous_attributes(node).find_map(|previous| path_attribute(previous, text))
}

pub(super) fn attribute_mentions_test(attribute: &str) -> bool {
    let compact: String = attribute.chars().filter(|ch| !ch.is_whitespace()).collect();
    let inner = compact
        .strip_prefix("#![")
        .or_else(|| compact.strip_prefix("#["))
        .or_else(|| compact.strip_prefix('['))
        .unwrap_or(&compact);
    if compact.contains("not(test)") || NON_TEST_ATTRIBUTES.iter().any(|prefix| inner.starts_with(prefix)) {
        return false;
    }
    let mut word = String::new();
    let mut quoted = false;
    for ch in attribute.chars() {
        match ch {
            '"' => {
                quoted = !quoted;
                word.clear();
            }
            _ if quoted => {}
            _ if ch.is_alphanumeric() || ch == '_' => word.push(ch),
            _ if std::mem::take(&mut word) == "test" => return true,
            _ => {}
        }
    }
    word == "test"
}

pub(super) fn macro_arguments(node: Node<'_>) -> Option<Node<'_>> {
    let mut cursor = node.walk();
    node.named_children(&mut cursor)
        .find(|child| child.kind() == "token_tree")
}

fn include_literal(node: Node<'_>) -> Option<Node<'_>> {
    let arguments = macro_arguments(node)?;
    let mut cursor = arguments.walk();
    arguments
        .named_children(&mut cursor)
        .find(|child| matches!(child.kind(), "string_literal" | "raw_string_literal"))
}

pub(super) fn record_include(node: Node<'_>, text: &str, in_test: bool, out: &mut Vec<RustImport>) {
    let Some(mac) = node.child_by_field_name("macro") else {
        return;
    };
    if node_text(text, mac).rsplit("::").next() != Some("include") {
        return;
    }
    let Some(literal) = include_literal(node) else {
        return;
    };
    let Some(path) = path_literal(node_text(text, literal)) else {
        return;
    };
    out.push(RustImport {
        line: node.start_position().row + 1,
        path,
        is_mod_decl: true,
        in_test,
    });
}
