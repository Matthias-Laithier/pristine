use rustc_hash::FxHashMap;
use tree_sitter::Node;

use crate::checks::definitions::{CheckLanguages, FileCheck};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::calls::calls_of;
use crate::syntax::parsing::typed_subtree_nodes;
use crate::syntax::python_calls::{import_bindings, local_name, qualified_callee};
use crate::syntax::python_scopes::{ancestors, own_nodes, parameters};
use crate::syntax::{Language, ParsedFile};

use super::finding;

const MIN_RECORDS: usize = 5;
const MIN_ENTRIES: usize = 10;
const MIN_LENGTH: usize = 100;
const MAX_DEPTH: usize = 12;
const MAX_STRING_LENGTH: usize = 1_000_000;
const DECODERS: &[&str] = &["json.loads", "orjson.loads", "ujson.loads", "simplejson.loads"];
const BOUNDARIES: &[&str] = &[
    "function_definition",
    "function_declaration",
    "generator_function_declaration",
    "method_definition",
    "lambda",
    "arrow_function",
    "function_expression",
    "class_definition",
    "list_comprehension",
    "set_comprehension",
    "dictionary_comprehension",
    "generator_expression",
];
const TARGETS: &[&str] = &["assignment", "augmented_assignment", "for_statement", "for_in_clause"];

type Bindings<'tree> = FxHashMap<String, Option<Node<'tree>>>;
type Scopes<'tree> = FxHashMap<Node<'tree>, Bindings<'tree>>;

fn field_children<'tree>(node: Node<'tree>, field: &str) -> Vec<Node<'tree>> {
    (0..node.child_count())
        .filter(|index| node.field_name_for_child(*index) == Some(field))
        .filter_map(|index| node.child(index))
        .collect()
}

fn assignment_writes<'tree>(
    parsed: &ParsedFile,
    node: Node<'tree>,
    body: Option<Node<'tree>>,
) -> Vec<(String, Option<Node<'tree>>)> {
    let Some(left) = node.child_by_field_name("left") else {
        return Vec::new();
    };
    if matches!(left.kind(), "attribute" | "subscript") {
        return Vec::new();
    }
    if left.kind() != "identifier" {
        return typed_subtree_nodes(left, &["identifier"])
            .into_iter()
            .map(|name| (parsed.node_text(name).to_string(), None))
            .collect();
    }
    let mut statement = node.parent();
    if statement.is_some_and(|parent| parent.kind() == "expression_statement") {
        statement = statement.and_then(|parent| parent.parent());
    }
    let direct = node.kind() == "assignment" && statement == body;
    vec![(
        parsed.node_text(left).to_string(),
        if direct {
            node.child_by_field_name("right")
        } else {
            None
        },
    )]
}

fn writes<'tree>(
    parsed: &ParsedFile,
    node: Node<'tree>,
    body: Option<Node<'tree>>,
) -> Vec<(String, Option<Node<'tree>>)> {
    if TARGETS.contains(&node.kind()) {
        return assignment_writes(parsed, node, body);
    }
    if matches!(
        node.kind(),
        "named_expression" | "function_definition" | "class_definition"
    ) {
        return vec![(
            node.child_by_field_name("name")
                .map(|name| parsed.node_text(name))
                .unwrap_or("")
                .to_string(),
            None,
        )];
    }
    if matches!(node.kind(), "import_statement" | "import_from_statement") {
        return field_children(node, "name")
            .into_iter()
            .map(|name| (local_name(&parsed.text, name), None))
            .collect();
    }
    if matches!(
        node.kind(),
        "as_pattern_target" | "global_statement" | "nonlocal_statement" | "delete_statement"
    ) {
        return typed_subtree_nodes(node, &["identifier"])
            .into_iter()
            .map(|name| (parsed.node_text(name).to_string(), None))
            .collect();
    }
    Vec::new()
}

fn bindings<'tree>(parsed: &ParsedFile, scope: Node<'tree>) -> Bindings<'tree> {
    let mut result: Bindings<'tree> = parameters(&parsed.text, scope)
        .into_iter()
        .map(|(name, _)| (name, None))
        .collect();
    let body = if scope.kind() == "module" {
        Some(scope)
    } else {
        scope.child_by_field_name("body")
    };
    for node in own_nodes(scope, BOUNDARIES, None) {
        for (name, value) in writes(parsed, node, body) {
            let value = if result.contains_key(&name) { None } else { value };
            result.insert(name, value);
        }
    }
    result
}

fn lookup<'tree>(parsed: &ParsedFile, node: Node<'tree>, scopes: &mut Scopes<'tree>) -> Option<Node<'tree>> {
    let name = parsed.node_text(node);
    for scope in ancestors(node) {
        if scope.kind() != "module" && !BOUNDARIES.contains(&scope.kind()) {
            continue;
        }
        if matches!(scope.kind(), "class_definition" | "lambda") {
            return None;
        }
        if !scopes.contains_key(&scope) {
            let scope_bindings = bindings(parsed, scope);
            scopes.insert(scope, scope_bindings);
        }
        if let Some(value) = scopes.get(&scope).and_then(|found| found.get(name)) {
            return match value {
                Some(value) if value.end_byte() <= node.start_byte() => Some(*value),
                _ => None,
            };
        }
    }
    None
}

#[derive(Debug)]
enum LiteralPart {
    Text(String),
    Bytes(Vec<u8>),
}

impl LiteralPart {
    fn push_char(&mut self, character: char) -> Option<()> {
        match self {
            Self::Text(value) => {
                value.push(character);
                Some(())
            }
            Self::Bytes(value) => {
                if !character.is_ascii() {
                    return None;
                }
                value.push(character as u8);
                Some(())
            }
        }
    }

    fn push_byte(&mut self, byte: u8) -> Option<()> {
        match self {
            Self::Text(value) => {
                value.push(char::from(byte));
                Some(())
            }
            Self::Bytes(value) => {
                value.push(byte);
                Some(())
            }
        }
    }

    fn push_codepoint(&mut self, codepoint: u32) -> Option<()> {
        match self {
            Self::Text(value) => {
                value.push(char::from_u32(codepoint)?);
                Some(())
            }
            Self::Bytes(_) => None,
        }
    }
}

fn hex_value(byte: u8) -> Option<u32> {
    match byte {
        b'0'..=b'9' => Some(u32::from(byte - b'0')),
        b'a'..=b'f' => Some(u32::from(byte - b'a') + 10),
        b'A'..=b'F' => Some(u32::from(byte - b'A') + 10),
        _ => None,
    }
}

fn parse_hex(text: &str, start: usize, count: usize) -> Option<(u32, usize)> {
    let bytes = text.as_bytes();
    if start.checked_add(count)? > bytes.len() {
        return None;
    }
    let mut value = 0u32;
    for &byte in &bytes[start..start + count] {
        value = value.checked_mul(16)?.checked_add(hex_value(byte)?)?;
    }
    Some((value, start + count))
}

fn parse_escape(text: &str, cursor: usize, part: &mut LiteralPart) -> Option<usize> {
    let bytes = text.as_bytes();
    let escape = *bytes.get(cursor)?;
    let next = cursor + 1;
    match escape {
        b'\n' => Some(next),
        b'\r' => {
            if bytes.get(next) == Some(&b'\n') {
                Some(next + 1)
            } else {
                Some(next)
            }
        }
        b'\\' | b'\'' | b'"' => {
            part.push_char(char::from(escape))?;
            Some(next)
        }
        b'a' => {
            part.push_char('\x07')?;
            Some(next)
        }
        b'b' => {
            part.push_char('\x08')?;
            Some(next)
        }
        b'f' => {
            part.push_char('\x0c')?;
            Some(next)
        }
        b'n' => {
            part.push_char('\n')?;
            Some(next)
        }
        b'r' => {
            part.push_char('\r')?;
            Some(next)
        }
        b't' => {
            part.push_char('\t')?;
            Some(next)
        }
        b'v' => {
            part.push_char('\x0b')?;
            Some(next)
        }
        b'0'..=b'7' => {
            let mut value = u32::from(escape - b'0');
            let mut end = next;
            for _ in 1..3 {
                let Some(&digit) = bytes.get(end) else {
                    break;
                };
                if !(b'0'..=b'7').contains(&digit) {
                    break;
                }
                value = value * 8 + u32::from(digit - b'0');
                end += 1;
            }
            if value > 0o777 {
                return None;
            }
            match part {
                LiteralPart::Bytes(value_bytes) => {
                    value_bytes.push(value as u8);
                }
                LiteralPart::Text(value_text) => {
                    value_text.push(char::from_u32(value)?);
                }
            }
            Some(end)
        }
        b'x' => {
            let (value, end) = parse_hex(text, next, 2)?;
            part.push_byte(value as u8)?;
            Some(end)
        }
        b'u' => {
            if matches!(part, LiteralPart::Bytes(_)) {
                part.push_char('\\')?;
                part.push_char('u')?;
                return Some(next);
            }
            let (value, end) = parse_hex(text, next, 4)?;
            part.push_codepoint(value)?;
            Some(end)
        }
        b'U' => {
            if matches!(part, LiteralPart::Bytes(_)) {
                part.push_char('\\')?;
                part.push_char('U')?;
                return Some(next);
            }
            let (value, end) = parse_hex(text, next, 8)?;
            part.push_codepoint(value)?;
            Some(end)
        }
        _ => {
            part.push_char('\\')?;
            let character = text[cursor..].chars().next()?;
            part.push_char(character)?;
            Some(cursor + character.len_utf8())
        }
    }
}

fn parse_one_literal(text: &str, cursor: &mut usize) -> Option<LiteralPart> {
    let bytes = text.as_bytes();
    let start = *cursor;
    let mut quote = start;
    while bytes.get(quote).is_some_and(u8::is_ascii_alphabetic) {
        quote += 1;
    }
    let prefix = &text[start..quote];
    if prefix.len() > 2
        || !matches!(
            prefix.to_ascii_lowercase().as_str(),
            "" | "r" | "u" | "b" | "br" | "rb" | "f" | "fr" | "rf"
        )
    {
        return None;
    }
    let lower = prefix.to_ascii_lowercase();
    if lower.contains('f') {
        return None;
    }
    let is_bytes = lower.contains('b');
    let raw = lower.contains('r');
    let quote_byte = *bytes.get(quote)?;
    if !matches!(quote_byte, b'\'' | b'"') {
        return None;
    }
    let triple = bytes.get(quote + 1) == Some(&quote_byte) && bytes.get(quote + 2) == Some(&quote_byte);
    let delimiter = if triple { 3 } else { 1 };
    let mut current = quote + delimiter;
    let mut part = if is_bytes {
        LiteralPart::Bytes(Vec::new())
    } else {
        LiteralPart::Text(String::new())
    };
    while current < bytes.len() {
        if bytes[current..].starts_with(&bytes[quote..quote + delimiter]) {
            *cursor = current + delimiter;
            return Some(part);
        }
        let byte = bytes[current];
        if byte == b'\\' {
            if raw {
                part.push_char('\\')?;
                current += 1;
                if current < bytes.len() {
                    let character = text[current..].chars().next()?;
                    part.push_char(character)?;
                    current += character.len_utf8();
                }
                continue;
            }
            current = parse_escape(text, current + 1, &mut part)?;
            continue;
        }
        if !triple && matches!(byte, b'\r' | b'\n') {
            return None;
        }
        let character = text[current..].chars().next()?;
        part.push_char(character)?;
        current += character.len_utf8();
    }
    None
}

fn literal(text: &str) -> Option<String> {
    let mut cursor = 0;
    let mut parts = Vec::new();
    while cursor < text.len() {
        let character = text[cursor..].chars().next()?;
        if character.is_whitespace() {
            cursor += character.len_utf8();
            continue;
        }
        if character == '#' {
            while cursor < text.len() {
                let current = text[cursor..].chars().next()?;
                cursor += current.len_utf8();
                if matches!(current, '\n' | '\r') {
                    break;
                }
            }
            continue;
        }
        parts.push(parse_one_literal(text, &mut cursor)?);
    }
    let mut iter = parts.into_iter();
    let first = iter.next()?;
    let is_bytes = matches!(first, LiteralPart::Bytes(_));
    let mut text_value = String::new();
    let mut bytes_value = Vec::new();
    for part in std::iter::once(first).chain(iter) {
        match (is_bytes, part) {
            (false, LiteralPart::Text(value)) => text_value.push_str(&value),
            (true, LiteralPart::Bytes(value)) => bytes_value.extend(value),
            _ => return None,
        }
    }
    if is_bytes {
        String::from_utf8(bytes_value).ok()
    } else {
        Some(text_value)
    }
}

fn stripped<'tree>(parsed: &ParsedFile, node: Node<'tree>, scopes: &mut Scopes<'tree>, depth: usize) -> Option<String> {
    let method = node.child_by_field_name("function")?;
    let arguments = node.child_by_field_name("arguments")?;
    if arguments.named_child_count() != 0
        || method
            .child_by_field_name("attribute")
            .map(|attribute| parsed.node_text(attribute))
            != Some("strip")
    {
        return None;
    }
    let value = static_string(parsed, method.child_by_field_name("object"), scopes, depth + 1)?;
    Some(value.trim().to_string())
}

fn static_string<'tree>(
    parsed: &ParsedFile,
    node: Option<Node<'tree>>,
    scopes: &mut Scopes<'tree>,
    depth: usize,
) -> Option<String> {
    let node = node?;
    if depth >= MAX_DEPTH {
        return None;
    }
    match node.kind() {
        "identifier" => static_string(parsed, lookup(parsed, node, scopes), scopes, depth + 1),
        "parenthesized_expression" if node.named_child_count() == 1 => {
            static_string(parsed, node.named_child(0), scopes, depth + 1)
        }
        "string" | "concatenated_string" => literal(parsed.node_text(node)),
        "binary_operator"
            if node
                .child_by_field_name("operator")
                .map(|operator| parsed.node_text(operator))
                == Some("+") =>
        {
            let left = static_string(parsed, node.child_by_field_name("left"), scopes, depth + 1)?;
            let right = static_string(parsed, node.child_by_field_name("right"), scopes, depth + 1)?;
            if left.chars().count() + right.chars().count() <= MAX_STRING_LENGTH {
                Some(left + &right)
            } else {
                None
            }
        }
        "call" => stripped(parsed, node, scopes, depth),
        _ => None,
    }
}

fn structured_json(value: Option<String>) -> bool {
    let Some(value) = value else {
        return false;
    };
    let trimmed = value.trim_start();
    if !trimmed.starts_with('[') && !trimmed.starts_with('{') {
        return false;
    }
    serde_json::from_str::<serde_json::Value>(&value).is_ok_and(|parsed| parsed.is_array() || parsed.is_object())
}

fn packed_records<'tree>(
    parsed: &ParsedFile,
    call: Node<'tree>,
    separator: Option<String>,
    scopes: &mut Scopes<'tree>,
) -> bool {
    let Some(separator) = separator else {
        return false;
    };
    if !matches!(separator.as_str(), "|" | ";" | "\n" | "\t" | ",") {
        return false;
    }
    let method = call.child_by_field_name("function");
    let receiver = method.and_then(|method| method.child_by_field_name("object"));
    let Some(value) = static_string(parsed, receiver, scopes, 0) else {
        return false;
    };
    let rows: Vec<&str> = value
        .split(separator.as_str())
        .filter(|row| !row.trim().is_empty())
        .collect();
    if rows.len() < MIN_RECORDS {
        return false;
    }
    if separator == "|" && value.chars().count() >= MIN_LENGTH && rows.len() >= MIN_ENTRIES {
        return true;
    }
    [":", "=", ",", "\t"]
        .into_iter()
        .filter(|field| *field != separator.as_str())
        .any(|field| rows.iter().all(|row| row.contains(field)))
}

fn input<'tree>(parsed: &ParsedFile, arguments: &[Node<'tree>]) -> Option<Node<'tree>> {
    for argument in arguments {
        if argument.kind() == "comment" {
            continue;
        }
        if argument.kind() != "keyword_argument" {
            return Some(*argument);
        }
        if argument
            .child_by_field_name("name")
            .map(|name| parsed.node_text(name))
            .is_some_and(|name| matches!(name, "s" | "json_data" | "data" | "sep"))
        {
            return argument.child_by_field_name("value");
        }
    }
    None
}

fn check_encoded_data(parsed: &ParsedFile) -> Vec<Finding> {
    if parsed.language != Language::Python
        || parsed.is_test
        || !["loads", "validate_json", "split"]
            .iter()
            .any(|token| parsed.text.contains(token))
    {
        return Vec::new();
    }
    let mut scopes = Scopes::default();
    let bindings = import_bindings(parsed);
    let mut findings = Vec::new();
    for (call, name, arguments) in calls_of(parsed, "call") {
        let qualified = qualified_callee(name.as_ref(), &bindings);
        let target = qualified.as_deref().unwrap_or(name.as_ref());
        let decoder =
            DECODERS.contains(&target) || name.ends_with(".model_validate_json") || name.ends_with(".validate_json");
        let message = if name.ends_with(".split")
            && packed_records(
                parsed,
                call,
                static_string(parsed, input(parsed, &arguments), &mut scopes, 0),
                &mut scopes,
            ) {
            Some("replace the delimiter-packed string with a structured collection")
        } else if decoder && structured_json(static_string(parsed, input(parsed, &arguments), &mut scopes, 0)) {
            Some("use a typed constructor or collection literal instead of decoding source-defined JSON")
        } else {
            None
        };
        if let Some(message) = message {
            findings.push(finding(parsed, call, "STR-31", Severity::Error, message));
        }
    }
    findings
}

pub(crate) const ENCODED_DATA: FileCheck = FileCheck {
    check_id: "STR-31",
    title: "Encoded Python Data Structures",
    summary: concat!(
        "Outside tests, static JSON objects/arrays passed to json, orjson, ujson or simplejson loads, model_validate_json ",
        "or validate_json. Follows single-assignment module and local names, aliases, literal + and strip(). ",
        "Also split on 10+ pipe-separated entries (100+ characters) or 5+ records with repeated fields ",
        "separated by pipes, semicolons, commas, tabs or newlines."
    ),
    languages: CheckLanguages::PythonOnly,
    run: check_encoded_data,
};
