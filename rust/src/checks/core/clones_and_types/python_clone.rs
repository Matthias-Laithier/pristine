//! STR-10 Python clone extraction.
//!
//! Two stages, exactly like the Python implementation: a cheap text pass
//! (`text_blocks`) that keeps functions with at least three code lines, then
//! an AST-confirmed pass (`function_bodies`) that keeps bodies of at least six
//! statements whose canonical dump is identical, including identifiers.

use std::collections::BTreeMap;

use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};
use tree_sitter::{Node, Tree};

use crate::files::classification::is_generated;
use crate::imports::python_statements::parse_python_ast;
use crate::reports::outcomes::{CloneBlockRecord, Outcome};
use crate::syntax::ParsedFile;

use super::io;
use super::python_dump::{
    body_statements, decorator_expressions, dump_statements, expression_name, named_children, text_of, walk_functions,
};
use super::structural::{decode_record, sha256_hex};

pub const MINIMUM_STATEMENTS: usize = 6;
pub const MINIMUM_CODE_LINES: usize = 3;
pub const EXEMPT_DECORATORS: &[&str] = &["overload", "abstractmethod"];

const RECORD_PREFIX: &str = "py-clone-v2\u{1f}";
const RECORD_SEPARATOR: char = '\u{1f}';
const NO_EXACT_HASH: &str = "-";

const LAYOUT_CHARACTERS: &[char] = &[' ', '\t', '\n', '\r', '\x0c', '\x0b', '(', ')', ',', '\'', '"', '\\'];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FunctionBody {
    pub path: String,
    pub line: usize,
    pub name: String,
    pub shape: String,
}

/// Stage one: candidate blocks with their canonical text keys.
pub fn extract_python_clone_blocks(text: &str) -> Vec<CloneBlockRecord> {
    text_blocks(text)
}

/// Extract clone records from an already parsed Python file.
pub fn extract_python_clone_blocks_with_tree(parsed: &ParsedFile) -> Vec<CloneBlockRecord> {
    records_from_tree(&parsed.text, parsed.root())
}

/// `text_blocks`: every `def` whose body has at least three code lines.
pub fn text_blocks(text: &str) -> Vec<CloneBlockRecord> {
    let mut blocks = Vec::new();
    let mut cursor = 0usize;
    let mut line = 1usize;
    while cursor < text.len() {
        match definition_at(text, cursor) {
            Some((body_start, end)) => {
                let body = strip_docstring(&text[body_start..end]);
                if has_code_lines(body) {
                    blocks.push((line, clone_key(body)));
                }
                line += text[cursor..end].matches('\n').count();
                cursor = end;
            }
            None => match text.as_bytes()[cursor..].iter().position(|byte| *byte == b'\n') {
                Some(offset) => {
                    cursor += offset + 1;
                    line += 1;
                }
                None => break,
            },
        }
    }
    blocks
}

fn is_horizontal(byte: u8) -> bool {
    byte == b' ' || byte == b'\t'
}

fn definition_at(text: &str, start: usize) -> Option<(usize, usize)> {
    let bytes = text.as_bytes();
    let length = bytes.len();
    let mut index = start;
    while index < length && is_horizontal(bytes[index]) {
        index += 1;
    }
    let indent_end = index;
    if text[index..].starts_with("async") && bytes.get(index + 5).is_some_and(|byte| is_horizontal(*byte)) {
        index += 5;
        while index < length && is_horizontal(bytes[index]) {
            index += 1;
        }
    }
    if !text[index..].starts_with("def") {
        return None;
    }
    index += 3;
    if !bytes.get(index).is_some_and(|byte| is_horizontal(*byte)) {
        return None;
    }
    while index < length && is_horizontal(bytes[index]) {
        index += 1;
    }
    let name_start = index;
    while index < length {
        let character = text[index..].chars().next()?;
        if character.is_alphanumeric() || character == '_' {
            index += character.len_utf8();
        } else {
            break;
        }
    }
    if index == name_start {
        return None;
    }
    while index < length && is_horizontal(bytes[index]) {
        index += 1;
    }
    if bytes.get(index) == Some(&b'[') {
        let mut close = index + 1;
        while close < length && bytes[close] != b']' && bytes[close] != b'\n' {
            close += 1;
        }
        if bytes.get(close) != Some(&b']') {
            return None;
        }
        index = close + 1;
        while index < length && is_horizontal(bytes[index]) {
            index += 1;
        }
    }
    index = parameter_group(bytes, index)?;
    while index < length && bytes[index] != b':' && bytes[index] != b'\n' {
        index += 1;
    }
    if bytes.get(index) != Some(&b':') {
        return None;
    }
    index += 1;
    while index < length && bytes[index] != b'\n' {
        index += 1;
    }
    if index >= length {
        return None;
    }
    index += 1;
    let body_start = index;
    let indent = &text[start..indent_end];
    loop {
        if index >= length {
            break;
        }
        let mut blank_end = index;
        while blank_end < length && is_horizontal(bytes[blank_end]) {
            blank_end += 1;
        }
        if bytes.get(blank_end) == Some(&b'\n') {
            index = blank_end + 1;
            continue;
        }
        if text[index..].starts_with(indent) {
            let mut deeper = index + indent.len();
            if deeper < length && is_horizontal(bytes[deeper]) {
                while deeper < length && is_horizontal(bytes[deeper]) {
                    deeper += 1;
                }
                while deeper < length && bytes[deeper] != b'\n' {
                    deeper += 1;
                }
                if deeper < length {
                    index = deeper + 1;
                    continue;
                }
            }
        }
        break;
    }
    Some((body_start, index))
}

fn parameter_group(bytes: &[u8], start: usize) -> Option<usize> {
    if bytes.get(start) != Some(&b'(') {
        return None;
    }
    let mut depth = 0i32;
    let mut index = start;
    while index < bytes.len() {
        match bytes[index] {
            b'(' => {
                depth += 1;
                if depth > 3 {
                    return None;
                }
            }
            b')' => {
                depth -= 1;
                if depth == 0 {
                    return Some(index + 1);
                }
            }
            _ => {}
        }
        index += 1;
    }
    None
}

fn strip_docstring(raw: &str) -> &str {
    let bytes = raw.as_bytes();
    let mut index = 0usize;
    while index < bytes.len() {
        let character = raw[index..].chars().next().expect("in bounds");
        if character.is_whitespace() {
            index += character.len_utf8();
        } else {
            break;
        }
    }
    if bytes
        .get(index)
        .is_some_and(|byte| matches!(byte, b'r' | b'R' | b'u' | b'U'))
    {
        index += 1;
    }
    let rest = &raw[index..];
    let rest_bytes = rest.as_bytes();
    if rest.starts_with("\"\"\"") || rest.starts_with("'''") {
        let delimiter = if rest.starts_with("\"\"\"") { "\"\"\"" } else { "'''" };
        if let Some(found) = rest[3..].find(delimiter) {
            return &rest[3 + found + 3..];
        }
        return raw;
    }
    if rest_bytes.first().is_some_and(|byte| matches!(byte, b'\'' | b'"')) {
        let quote = rest_bytes[0];
        let mut close = 1usize;
        while close < rest_bytes.len() && rest_bytes[close] != quote && rest_bytes[close] != b'\n' {
            close += 1;
        }
        if rest_bytes.get(close) == Some(&quote) {
            return &rest[close + 1..];
        }
    }
    raw
}

fn has_code_lines(body: &str) -> bool {
    let mut count = 0usize;
    for line in body.split('\n') {
        let trimmed = line.trim_start_matches([' ', '\t']);
        let Some(character) = trimmed.chars().next() else {
            continue;
        };
        if !character.is_whitespace() && character != '#' {
            count += 1;
            if count >= MINIMUM_CODE_LINES {
                return true;
            }
        }
    }
    false
}

fn is_prefix_character(character: char) -> bool {
    matches!(character, 'r' | 'R' | 'b' | 'B' | 'u' | 'U' | 'f' | 'F')
}

fn boundary_before(text: &str, index: usize) -> bool {
    text[..index]
        .chars()
        .next_back()
        .is_none_or(|character| !(character.is_alphanumeric() || character == '_'))
}

/// `COMMENT_OR_STRING_PREFIX.sub("", body).translate(LAYOUT_CHARACTERS)`.
fn clone_key(body: &str) -> String {
    let bytes = body.as_bytes();
    let mut without_comments = String::with_capacity(body.len());
    let mut index = 0usize;
    while index < bytes.len() {
        if bytes[index] == b'#' {
            while index < bytes.len() && bytes[index] != b'\n' {
                index += 1;
            }
            continue;
        }
        let character = body[index..].chars().next().expect("in bounds");
        without_comments.push(character);
        index += character.len_utf8();
    }
    let bytes = without_comments.as_bytes();
    let mut stripped = String::with_capacity(without_comments.len());
    let mut index = 0usize;
    while index < bytes.len() {
        let character = without_comments[index..].chars().next().expect("in bounds");
        if is_prefix_character(character) && boundary_before(&without_comments, index) {
            let mut removed = false;
            for width in [2usize, 1] {
                if index + width <= bytes.len()
                    && bytes[index..index + width]
                        .iter()
                        .all(|byte| is_prefix_character(*byte as char))
                    && bytes
                        .get(index + width)
                        .is_some_and(|byte| matches!(byte, b'\'' | b'"'))
                {
                    index += width;
                    removed = true;
                    break;
                }
            }
            if removed {
                continue;
            }
        }
        stripped.push(character);
        index += character.len_utf8();
    }
    stripped.retain(|character| !LAYOUT_CHARACTERS.contains(&character));
    stripped
}

/// Stage two: confirmed bodies for the candidate lines of one file.
pub fn function_bodies(path: &str, text: &str, tree: &Tree, lines: &FxHashSet<usize>) -> Vec<FunctionBody> {
    function_bodies_from_root(path, text, tree.root_node(), lines)
}

fn function_bodies_from_root(path: &str, text: &str, root: Node<'_>, lines: &FxHashSet<usize>) -> Vec<FunctionBody> {
    let mut bodies = Vec::new();
    for function in walk_functions(text, root, Some(lines)) {
        let definition = function.definition;
        let decorators = function.wrapper.map(decorator_expressions).unwrap_or_default();
        if decorators.iter().any(|decorator| {
            expression_name(text, *decorator).is_some_and(|name| EXEMPT_DECORATORS.contains(&name.as_str()))
        }) {
            continue;
        }
        let statements = body_statements(text, definition);
        if !is_long_python_body(&statements) {
            continue;
        }
        let name = definition
            .child_by_field_name("name")
            .map(|node| text_of(text, node).to_string())
            .unwrap_or_default();
        bodies.push(FunctionBody {
            path: path.to_string(),
            line: definition.start_position().row + 1,
            name,
            shape: dump_statements(text, &statements),
        });
    }
    bodies
}

struct DecodedCloneRecord<'a> {
    key: &'a str,
    exact: Option<(&'a str, &'a str)>,
    current: bool,
}

fn decode_clone_record(record: &str) -> DecodedCloneRecord<'_> {
    if let Some(rest) = record.strip_prefix(RECORD_PREFIX)
        && let Some((hash, rest)) = rest.split_once(RECORD_SEPARATOR)
        && let Some((name, key)) = rest.split_once(RECORD_SEPARATOR)
    {
        let exact = (hash != NO_EXACT_HASH).then_some((hash, name));
        return DecodedCloneRecord {
            key,
            exact,
            current: true,
        };
    }
    DecodedCloneRecord {
        key: record,
        exact: None,
        current: false,
    }
}

fn encode_clone_record(key: &str, exact: Option<(&str, &str)>) -> String {
    let (hash, name) = exact.unwrap_or((NO_EXACT_HASH, ""));
    format!("{RECORD_PREFIX}{hash}{RECORD_SEPARATOR}{name}{RECORD_SEPARATOR}{key}")
}

fn records_from_blocks(text: &str, root: Node<'_>, blocks: Vec<CloneBlockRecord>) -> Vec<CloneBlockRecord> {
    let lines: FxHashSet<usize> = blocks.iter().map(|(line, _)| *line).collect();
    let exact_by_line: FxHashMap<usize, (String, String)> = function_bodies_from_root("", text, root, &lines)
        .into_iter()
        .map(|body| {
            let hash = sha256_hex(body.shape.as_bytes());
            (body.line, (hash, body.name))
        })
        .collect();
    blocks
        .into_iter()
        .map(|(line, key)| {
            let exact = exact_by_line
                .get(&line)
                .map(|(hash, name)| (hash.as_str(), name.as_str()));
            (line, encode_clone_record(&key, exact))
        })
        .collect()
}

fn records_from_tree(text: &str, root: Node<'_>) -> Vec<CloneBlockRecord> {
    records_from_blocks(text, root, text_blocks(text))
}

/// `_long_python_body`: six statements, counting nested block statements and
/// nested function/class bodies, exactly like the AST walk.
pub fn is_long_python_body(statements: &[Node<'_>]) -> bool {
    let mut remaining = MINIMUM_STATEMENTS;
    let mut pending: Vec<(Node<'_>, bool)> = statements.iter().map(|node| (*node, true)).collect();
    while let Some((node, is_statement)) = pending.pop() {
        if is_statement {
            remaining -= 1;
            if remaining == 0 {
                return true;
            }
        }
        if node.kind() == "block" {
            for child in named_children(node) {
                if child.kind() == "comment" || child.kind() == "case_clause" {
                    continue;
                }
                pending.push((child, true));
            }
        } else {
            for child in named_children(node) {
                pending.push((child, false));
            }
        }
    }
    false
}

/// Groups identical bodies per file, then globally by `(text key, exact hash)`.
pub fn clone_groups(paths: &[String], outcomes: &FxHashMap<String, Outcome>) -> Vec<Vec<FunctionBody>> {
    if paths.is_empty() {
        return Vec::new();
    }
    let harvested: Vec<(String, Vec<CloneBlockRecord>)> = paths
        .par_iter()
        .map(|path| {
            let blocks = match outcomes.get(path) {
                Some(Outcome::Checked(checked)) => checked.py_blocks.clone(),
                _ => match io::read_text(path) {
                    Some(text) if !is_generated(&text) => extract_python_clone_blocks(&text),
                    _ => Vec::new(),
                },
            };
            (path.clone(), blocks)
        })
        .collect();

    let mut counts: FxHashMap<String, usize> = FxHashMap::default();
    for (_, blocks) in &harvested {
        for (_, record) in blocks {
            *counts.entry(decode_clone_record(record).key.to_string()).or_insert(0) += 1;
        }
    }
    if counts.is_empty() {
        return Vec::new();
    }

    let mut lines_by_path: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    let mut key_by_line: FxHashMap<(String, usize), String> = FxHashMap::default();
    let mut confirmed: Vec<(String, Vec<FunctionBody>)> = Vec::new();
    for (path, blocks) in &harvested {
        let mut direct = Vec::new();
        let mut legacy_lines = Vec::new();
        for (line, record) in blocks {
            let decoded = decode_clone_record(record);
            if counts.get(decoded.key).copied().unwrap_or(0) <= 1 {
                continue;
            }
            key_by_line.insert((path.clone(), *line), decoded.key.to_string());
            if !decoded.current {
                let structural = match outcomes.get(path) {
                    Some(Outcome::Checked(checked)) => checked
                        .structural_blocks
                        .iter()
                        .find(|(candidate, _)| candidate == line)
                        .and_then(|(line, payload)| decode_record(path, *line, payload)),
                    _ => None,
                };
                if let Some(body) = structural {
                    direct.push(FunctionBody {
                        path: body.path,
                        line: body.line,
                        name: body.name,
                        shape: body.exact_hash,
                    });
                } else {
                    legacy_lines.push(*line);
                }
            } else if let Some((hash, name)) = decoded.exact {
                direct.push(FunctionBody {
                    path: path.clone(),
                    line: *line,
                    name: name.to_string(),
                    shape: hash.to_string(),
                });
            }
        }
        if !direct.is_empty() {
            confirmed.push((path.clone(), direct));
        }
        if !legacy_lines.is_empty() {
            lines_by_path.insert(path.clone(), legacy_lines);
        }
    }

    let candidates: Vec<(String, Vec<usize>)> = lines_by_path.into_iter().collect();
    let legacy_confirmed: Vec<(String, Vec<FunctionBody>)> = candidates
        .par_iter()
        .map(|(path, lines)| {
            let Some(text) = io::read_text(path) else {
                return (path.clone(), Vec::new());
            };
            let Some(tree) = parse_python_ast(&text) else {
                return (path.clone(), Vec::new());
            };
            let wanted: FxHashSet<usize> = lines.iter().copied().collect();
            let mut bodies = function_bodies(path, &text, &tree, &wanted);
            for body in &mut bodies {
                body.shape = sha256_hex(body.shape.as_bytes());
            }
            (path.clone(), bodies)
        })
        .collect();
    confirmed.extend(legacy_confirmed);
    confirmed.sort_by(|left, right| left.0.cmp(&right.0));
    for (_, bodies) in &mut confirmed {
        bodies.sort_by_key(|body| body.line);
    }

    let mut groups: Vec<Vec<FunctionBody>> = Vec::new();
    let mut index_by_key: FxHashMap<(String, String), usize> = FxHashMap::default();
    for (_, bodies) in confirmed {
        for body in bodies {
            let Some(key) = key_by_line.get(&(body.path.clone(), body.line)) else {
                continue;
            };
            let group_key = (key.clone(), body.shape.clone());
            let slot = match index_by_key.get(&group_key) {
                Some(slot) => *slot,
                None => {
                    groups.push(Vec::new());
                    index_by_key.insert(group_key, groups.len() - 1);
                    groups.len() - 1
                }
            };
            groups[slot].push(body);
        }
    }
    groups
        .into_iter()
        .filter(|members| members.len() > 1)
        .map(|mut members| {
            members.sort_by(|left, right| (left.path.as_str(), left.line).cmp(&(right.path.as_str(), right.line)));
            members
        })
        .collect()
}

/// Other group members formatted for the finding message.
pub fn other_members(group: &[FunctionBody], reported: &FunctionBody) -> String {
    group
        .iter()
        .filter(|body| !std::ptr::eq(*body, reported))
        .map(|body| format!("{} at {}:{}", body.name, body.path, body.line))
        .collect::<Vec<_>>()
        .join(", ")
}

pub fn is_reported<'a>(group: &'a [FunctionBody], checked: &FxHashSet<String>) -> Option<&'a FunctionBody> {
    group.iter().find(|body| checked.contains(&body.path))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SETTLE_BODY: &str = "    total = 0\n    for line in order.lines:\n        if line.refunded:\n            continue\n        total += line.amount\n    order.total = total\n    return total\n";
    const SHORT_BODY: &str =
        "    total = sum(line.amount for line in order.lines)\n    order.total = total\n    return total\n";

    fn module(name: &str, body: &str) -> String {
        format!("def {name}(order):\n    \"\"\"Settle the order.\"\"\"\n{body}")
    }

    fn bodies(text: &str) -> Vec<FunctionBody> {
        let tree = parse_python_ast(text).expect("parse");
        let lines: FxHashSet<usize> = (1..=text.lines().count()).collect();
        function_bodies("a.py", text, &tree, &lines)
    }

    #[test]
    fn stage_one_keeps_only_three_code_line_bodies_without_docstrings() {
        let blocks = extract_python_clone_blocks(&module("settle", SETTLE_BODY));
        assert_eq!(blocks.len(), 1);
        assert_eq!(blocks[0].0, 1);
        assert!(!blocks[0].1.contains("Settle the order"));
        let tiny = "    total = order.total\n    return total\n";
        assert!(extract_python_clone_blocks(&module("short", tiny)).is_empty());
        assert!(extract_python_clone_blocks("def f():\n    pass\n").is_empty());
        // Stage one keeps three-line bodies; the statement threshold rejects
        // them in stage two.
        assert_eq!(extract_python_clone_blocks(&module("short", SHORT_BODY)).len(), 1);
    }

    #[test]
    fn stage_two_requires_six_statements_and_matches_identifiers() {
        let found = bodies(&module("settle", SETTLE_BODY));
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].name, "settle");
        assert_eq!(found[0].line, 1);
        assert!(bodies(&module("short", SHORT_BODY)).is_empty());
        let renamed = bodies(&module("settle", &SETTLE_BODY.replace("total", "amount_due")));
        assert_eq!(renamed.len(), 1);
        assert_ne!(found[0].shape, renamed[0].shape);
    }

    #[test]
    fn nested_blocks_count_towards_the_threshold() {
        let five = "    if order.open:\n        order.close()\n        order.notify()\n    else:\n        order.audit()\n    log(order)\n";
        let six = format!("{five}    order.save()\n");
        assert!(bodies(&module("close", five)).is_empty());
        assert_eq!(bodies(&module("close", &six)).len(), 1);
    }

    #[test]
    fn overloads_protocol_methods_and_generated_files_are_exempt() {
        let overload = format!("@overload\n{}", module("settle", SETTLE_BODY));
        assert!(bodies(&overload).is_empty());
        let protocol = format!(
            "class Owner(Protocol):\n{}",
            module("settle", SETTLE_BODY)
                .lines()
                .map(|line| format!("    {line}\n"))
                .collect::<String>()
        );
        assert!(bodies(&protocol).is_empty());
        let plain_protocol_removed = "class Owner:\n".to_string()
            + &module("settle", SETTLE_BODY)
                .lines()
                .map(|line| format!("    {line}\n"))
                .collect::<String>();
        assert_eq!(bodies(&plain_protocol_removed).len(), 1);
    }
}
