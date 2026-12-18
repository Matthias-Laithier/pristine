use tree_sitter::Node;

use crate::syntax::parsing::{function_name, is_async, line_of};
use crate::syntax::{ParsedFile, named_children};

use super::super::structural::MINIMUM_STATEMENTS;

const SEPARATOR: char = '\u{1f}';
const IGNORED: &[&str] = &["line_comment", "block_comment", "doc_comment", "attribute_item"];
const PATH_PARENTS: &[&str] = &["scoped_identifier", "scoped_type_identifier"];
const PATTERN_PARENTS: &[&str] = &["let_declaration", "let_condition", "for_expression", "parameter"];

type Bindings<'a> = rustc_hash::FxHashMap<&'a str, u32>;

pub fn extract_rust_clone_blocks(parsed: &ParsedFile) -> Vec<(String, usize, String)> {
    functions(parsed)
        .into_iter()
        .filter_map(|function| {
            let body = long_body(function)?;
            let name = function_name(&parsed.text, function).to_string();
            Some((name, line_of(function), exact_digest(body, &parsed.text)))
        })
        .collect()
}

pub fn extract_rust_structural_blocks(parsed: &ParsedFile) -> Vec<(String, usize, String, String, u32)> {
    functions(parsed)
        .into_iter()
        .filter_map(|function| structural_record(function, &parsed.text))
        .collect()
}

fn functions(parsed: &ParsedFile) -> Vec<Node<'_>> {
    parsed
        .nodes_of(&["function_item"])
        .into_iter()
        .filter(|function| !is_test_item(*function, &parsed.text))
        .collect()
}

fn long_body(function: Node<'_>) -> Option<Node<'_>> {
    let body = function.child_by_field_name("body")?;
    let statements = named_children(body)
        .into_iter()
        .filter(|statement| !IGNORED.contains(&statement.kind()))
        .count();
    (statements >= MINIMUM_STATEMENTS).then_some(body)
}

fn structural_record(function: Node<'_>, text: &str) -> Option<(String, usize, String, String, u32)> {
    let body = long_body(function)?;
    let statements = named_children(body)
        .into_iter()
        .filter(|statement| !IGNORED.contains(&statement.kind()))
        .count();
    let name = function_name(text, function).to_string();
    let shape = structural_digest(function, body, text)?;
    Some((
        name,
        line_of(function),
        shape,
        exact_digest(body, text),
        statements as u32,
    ))
}

fn is_test_item(node: Node<'_>, text: &str) -> bool {
    std::iter::successors(Some(node), |current| current.parent())
        .filter(|item| matches!(item.kind(), "function_item" | "mod_item" | "impl_item"))
        .any(|item| has_test_attribute(item, text))
}

fn has_test_attribute(node: Node<'_>, text: &str) -> bool {
    let mut previous = node.prev_named_sibling();
    while let Some(attribute) = previous.filter(|attribute| attribute.kind() == "attribute_item") {
        let compact: String = text[attribute.byte_range()].split_whitespace().collect();
        if compact.contains("test")
            && !compact.contains("not(test)")
            && (compact.starts_with("#[test]") || compact.contains("::test") || compact.contains("cfg("))
        {
            return true;
        }
        previous = attribute.prev_named_sibling();
    }
    false
}

fn exact_digest(body: Node<'_>, text: &str) -> String {
    let mut hasher = blake3::Hasher::new();
    hash_body(body, text, None, &mut hasher);
    hasher.finalize().to_hex().to_string()
}

fn structural_digest(function: Node<'_>, body: Node<'_>, text: &str) -> Option<String> {
    let mut names = Vec::new();
    seed_parameters(function, text, &mut names);
    let params = names.len() as u32;
    collect_bindings(body, text, &mut names, false);
    let mut bindings: Bindings<'_> = Bindings::default();
    for name in names {
        let next = bindings.len() as u32;
        bindings.entry(name).or_insert(next);
    }
    let mut hasher = blake3::Hasher::new();
    hash_token(&mut hasher, if is_async(function) { "async" } else { "fn" });
    hasher.update(&[SEPARATOR as u8]);
    hasher.update(&params.to_le_bytes());
    hash_body(body, text, Some(&bindings), &mut hasher).then(|| hasher.finalize().to_hex().to_string())
}

fn hash_body(body: Node<'_>, text: &str, bindings: Option<&Bindings<'_>>, hasher: &mut blake3::Hasher) -> bool {
    let mut control = false;
    let mut pending = vec![body];
    while let Some(node) = pending.pop() {
        let kind = node.kind();
        if IGNORED.contains(&kind) {
            continue;
        }
        control |= matches!(
            kind,
            "if_expression" | "match_expression" | "for_expression" | "while_expression" | "loop_expression"
        );
        if node.named_child_count() > 0 {
            hash_token(hasher, kind);
        } else if let Some(bindings) = bindings {
            hash_leaf(node, text, bindings, hasher);
        } else if node.is_named() {
            hash_token(hasher, &text[node.byte_range()]);
        } else {
            hash_token(hasher, kind);
        }
        pending.extend((0..node.child_count()).rev().filter_map(|index| node.child(index)));
    }
    control
}

fn hash_leaf(node: Node<'_>, text: &str, bindings: &Bindings<'_>, hasher: &mut blake3::Hasher) {
    let name = &text[node.byte_range()];
    let normal = matches!(node.kind(), "identifier" | "shorthand_field_identifier" | "self") && !is_path_segment(node);
    match bindings.get(name).copied().filter(|_| normal) {
        Some(index) => {
            hasher.update(&[SEPARATOR as u8]);
            hasher.update(&index.to_le_bytes());
        }
        None => hash_token(hasher, name),
    }
}

fn hash_token(hasher: &mut blake3::Hasher, token: &str) {
    hasher.update(&[SEPARATOR as u8]);
    hasher.update(token.as_bytes());
}

fn seed_parameters<'a>(function: Node<'_>, text: &'a str, names: &mut Vec<&'a str>) {
    let Some(parameters) = function.child_by_field_name("parameters") else {
        return;
    };
    for parameter in named_children(parameters) {
        match parameter.child_by_field_name("pattern") {
            Some(pattern) => collect_bindings(pattern, text, names, true),
            None => names.push("self"),
        }
    }
}

fn collect_bindings<'a>(node: Node<'_>, text: &'a str, names: &mut Vec<&'a str>, pattern: bool) {
    if pattern && is_path_segment(node) {
        return;
    }
    if pattern && matches!(node.kind(), "identifier" | "shorthand_field_identifier" | "self") {
        names.push(&text[node.byte_range()]);
        return;
    }
    for index in 0..node.child_count() {
        let Some(child) = node.child(index) else {
            continue;
        };
        if child.is_named() && !(pattern && node.field_name_for_child(index) == Some("type")) {
            collect_bindings(child, text, names, pattern || is_pattern_field(node, index));
        }
    }
}

fn is_pattern_field(parent: Node<'_>, index: u32) -> bool {
    let field = parent.field_name_for_child(index);
    if parent.kind() == "match_pattern" {
        return field != Some("condition");
    }
    field == Some("pattern") && PATTERN_PARENTS.contains(&parent.kind())
}

fn is_path_segment(node: Node<'_>) -> bool {
    node.parent()
        .is_some_and(|parent| PATH_PARENTS.contains(&parent.kind()))
}
