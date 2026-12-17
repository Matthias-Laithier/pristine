//! STR-23: duplicate type and model definitions.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Mutex, PoisonError};

use rayon::prelude::*;
use regex::{Captures, Regex};
use rustc_hash::{FxHashMap, FxHashSet};

use crate::checks::definitions::{PathCheck, PathCheckContext};
use crate::files::path_roles::{PYTEST_CONFTEST, TEST_FILE_NAME, VENDORED_DIRECTORIES, holds_test_material};
use crate::imports::edges::read_source_text;
use crate::imports::python_statements::parse_python_ast;
use crate::imports::repository::files::path_suffix;
use crate::imports::repository::roots::{RootCaches, nearest_manifest_root_with};
use crate::imports::repository::session::is_generated;
use crate::reports::findings::{Finding, Severity};

use super::contract_features::isolated_features;
use super::io;
use super::python_dump::{named_children, statement_nodes, text_of, unwrap_decorated};

pub const CHECK_ID: &str = "STR-23";
const TS_SUFFIXES: &[&str] = &[".ts", ".tsx", ".mts", ".cts"];
const DECLARATION_ENDINGS: &[&str] = &[".d.ts", ".d.mts", ".d.cts"];
const PY_MANIFESTS: &[&str] = &["pyproject.toml", "setup.py", "setup.cfg"];
const TS_MANIFESTS: &[&str] = &["package.json", "tsconfig.json"];
const MIN_FIELDS: usize = 3;
const MIN_RENAMED_FIELDS: usize = 5;
const JACCARD_THRESHOLD: f64 = 0.75;
const EXEMPT_FOLDERS: &[&str] = &[
    "alembic",
    "generated",
    "vendored",
    "stories",
    "fixtures",
    "examples",
    "scripts",
    "template",
    "templates",
];
const EXEMPT_EXACT_NAMES: &[&str] = &[
    "props", "state", "options", "config", "settings", "params", "result", "response", "request", "error", "payload",
    "event", "action", "context", "metadata", "filters", "query", "row", "item", "node",
];
const EXEMPT_SUFFIXES: &[&str] = &[
    "props",
    "state",
    "context",
    "contextvalue",
    "options",
    "config",
    "settings",
    "args",
    "params",
];
pub const SUMMARY: &str = "Python models (BaseModel, dataclass, TypedDict) and TypeScript interfaces or object type aliases with at least 3 fields that duplicate a type in another file within the same manifest root and ecosystem: either matching by name with Jaccard field similarity >= 0.75, or sharing the exact same 5+ field names under a different name. Tests, declaration files, migrations, generated code, generic boilerplate names, distinct inheritance bases, and isolated feature boundaries are exempt.";

const PYTHON_MODEL_BASES: &[&str] = &["BaseModel", "TypedDict"];
const PYTHON_SKIP_BASES: &[&str] = &["BaseModel", "TypedDict", "Generic", "Protocol", "object"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum Ecosystem {
    Python,
    TypeScript,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct TypeRecord {
    path: String,
    line: usize,
    name: String,
    fields: BTreeSet<String>,
    bases: BTreeSet<String>,
    ecosystem: Ecosystem,
    root: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtractedType {
    name: String,
    line: usize,
    fields: BTreeSet<String>,
    bases: BTreeSet<String>,
}

fn compares_directory(directory: &str) -> bool {
    let parts: Vec<&str> = directory.split('/').collect();
    !parts.iter().any(|part| VENDORED_DIRECTORIES.contains(part))
        && !parts.iter().any(|part| holds_test_material(part))
        && !parts.iter().any(|part| {
            let lowered = part.to_lowercase();
            EXEMPT_FOLDERS.contains(&lowered.as_str())
                || lowered.contains("migration")
                || lowered.ends_with("generated")
        })
}

fn is_exempt_name(name: &str) -> bool {
    let lowered = name.trim_start_matches('_').to_lowercase();
    EXEMPT_EXACT_NAMES.contains(&lowered.as_str()) || EXEMPT_SUFFIXES.iter().any(|suffix| lowered.ends_with(suffix))
}

fn ecosystem_for(path: &str) -> Option<Ecosystem> {
    let lowered = path.to_lowercase();
    if DECLARATION_ENDINGS.iter().any(|ending| lowered.ends_with(ending)) || lowered.contains(".stories.") {
        return None;
    }
    let suffix = path_suffix(&lowered);
    let ecosystem = if suffix == ".py" {
        Ecosystem::Python
    } else if TS_SUFFIXES.contains(&suffix) {
        Ecosystem::TypeScript
    } else {
        return None;
    };
    let (folder, name) = lowered.rsplit_once('/').unwrap_or(("", lowered.as_str()));
    if name == PYTEST_CONFTEST || TEST_FILE_NAME.is_match(name) || !compares_directory(folder) {
        return None;
    }
    Some(ecosystem)
}

// ---------------------------------------------------------------------------
// Python extraction
// ---------------------------------------------------------------------------

fn last_name(text: &str, node: tree_sitter::Node<'_>) -> Option<String> {
    let mut current = node;
    loop {
        match current.kind() {
            "type" | "subscript" => {
                let inner = if current.kind() == "type" {
                    named_children(current).into_iter().next()
                } else {
                    current.child_by_field_name("value")
                };
                current = inner?;
            }
            _ => break,
        }
    }
    match current.kind() {
        "identifier" => Some(text_of(text, current).to_string()),
        "attribute" => current
            .child_by_field_name("attribute")
            .map(|name| text_of(text, name).to_string()),
        "generic_type" => named_children(current)
            .into_iter()
            .next()
            .and_then(|base| last_name(text, base)),
        "member_type" => named_children(current)
            .into_iter()
            .next_back()
            .and_then(|member| last_name(text, member)),
        "dotted_name" => text_of(text, current).rsplit('.').next().map(str::to_string),
        _ => None,
    }
}

fn is_dataclass_class(text: &str, wrapper: Option<tree_sitter::Node<'_>>) -> bool {
    let Some(wrapper) = wrapper else {
        return false;
    };
    named_children(wrapper)
        .into_iter()
        .filter(|child| child.kind() == "decorator")
        .filter_map(|decorator| named_children(decorator).into_iter().next())
        .any(|decorator| {
            let target = if decorator.kind() == "call" {
                decorator.child_by_field_name("function").unwrap_or(decorator)
            } else {
                decorator
            };
            last_name(text, target).as_deref() == Some("dataclass")
        })
}

fn class_bases(
    text: &str,
    class: tree_sitter::Node<'_>,
    wrapper: Option<tree_sitter::Node<'_>>,
) -> (bool, BTreeSet<String>) {
    let mut names = Vec::new();
    if let Some(superclasses) = class.child_by_field_name("superclasses") {
        for base in named_children(superclasses) {
            if base.kind() == "keyword_argument" {
                continue;
            }
            if let Some(name) = last_name(text, base) {
                names.push(name);
            }
        }
    }
    if names.iter().any(|name| name == "BaseSettings") {
        return (false, BTreeSet::new());
    }
    let is_model =
        is_dataclass_class(text, wrapper) || names.iter().any(|name| PYTHON_MODEL_BASES.contains(&name.as_str()));
    let bases = names
        .into_iter()
        .filter(|name| !PYTHON_SKIP_BASES.contains(&name.as_str()))
        .collect();
    (is_model, bases)
}

fn class_fields(text: &str, class: tree_sitter::Node<'_>) -> BTreeSet<String> {
    let mut fields = BTreeSet::new();
    let Some(block) = class.child_by_field_name("body") else {
        return fields;
    };
    for statement in statement_nodes(block) {
        let assignment = if statement.kind() == "expression_statement" {
            match named_children(statement).into_iter().next() {
                Some(inner) => inner,
                None => continue,
            }
        } else {
            statement
        };
        if assignment.kind() != "assignment" {
            continue;
        }
        let Some(left) = assignment.child_by_field_name("left") else {
            continue;
        };
        if left.kind() != "identifier" {
            continue;
        }
        let name = text_of(text, left);
        if name.starts_with('_') || name == "model_config" {
            continue;
        }
        if assignment
            .child_by_field_name("type")
            .and_then(|annotation| last_name(text, annotation))
            .as_deref()
            == Some("ClassVar")
        {
            continue;
        }
        fields.insert(name.to_string());
    }
    fields
}

fn has_python_type_marker(text: &str) -> bool {
    text.contains("class ")
        && ["BaseModel", "dataclass", "TypedDict"]
            .iter()
            .any(|marker| text.contains(marker))
}

/// `extract_python_types`.
pub fn extract_python_types(text: &str) -> Vec<ExtractedType> {
    if !has_python_type_marker(text) {
        return Vec::new();
    }
    let Some(tree) = parse_python_ast(text) else {
        return Vec::new();
    };
    let mut extracted = Vec::new();
    for statement in named_children(tree.root_node()) {
        let wrapper = (statement.kind() == "decorated_definition").then_some(statement);
        let class = unwrap_decorated(statement);
        if class.kind() != "class_definition" {
            continue;
        }
        let (is_model, bases) = class_bases(text, class, wrapper);
        if !is_model {
            continue;
        }
        let fields = class_fields(text, class);
        if fields.len() < MIN_FIELDS {
            continue;
        }
        let Some(name) = class
            .child_by_field_name("name")
            .map(|name| text_of(text, name).to_string())
        else {
            continue;
        };
        extracted.push(ExtractedType {
            name,
            line: class.start_position().row + 1,
            fields,
            bases,
        });
    }
    extracted
}

// ---------------------------------------------------------------------------
// TypeScript extraction
// ---------------------------------------------------------------------------

const JS_NOISE_PATTERN: &str = r#""(?:\\.|[^"\\\n])*"|'(?:\\.|[^'\\\n])*'|`(?:\\.|[^`\\])*`|(//[^\n]*|/\*[\s\S]*?\*/)"#;
const DECLARATION_PATTERN: &str = r"(?:^|\n)(?:export[ \t]+)?(declare[ \t]+)?(interface|type)[ \t]+([A-Za-z_$][\w$]*)";
const IDENTIFIER_PATTERN: &str = r"[A-Za-z_$][\w$]*";
const EXTENDS_PATTERN: &str = r"extends\b";
const WHITESPACE: &[char] = &[' ', '\t', '\r', '\n'];
const CONTINUATION_PREVIOUS: &[char] = &[':', '|', '&', '='];
const CONTINUATION_NEXT: &[char] = &['|', '&', '?', ':'];

static JS_NOISE: std::sync::LazyLock<Regex> =
    std::sync::LazyLock::new(|| Regex::new(JS_NOISE_PATTERN).expect("valid JS noise regex"));
static DECLARATION: std::sync::LazyLock<Regex> =
    std::sync::LazyLock::new(|| Regex::new(DECLARATION_PATTERN).expect("valid declaration regex"));
static IDENTIFIER: std::sync::LazyLock<Regex> =
    std::sync::LazyLock::new(|| Regex::new(IDENTIFIER_PATTERN).expect("valid identifier regex"));
static EXTENDS: std::sync::LazyLock<Regex> =
    std::sync::LazyLock::new(|| Regex::new(EXTENDS_PATTERN).expect("valid extends regex"));

fn strip_noise(text: &str) -> String {
    JS_NOISE
        .replace_all(text, |captures: &Captures<'_>| {
            let matched = captures.get(0).map(|found| found.as_str()).unwrap_or("");
            let newlines = matched.matches('\n').count();
            if newlines > 0 {
                "\n".repeat(newlines)
            } else {
                String::from(" ")
            }
        })
        .into_owned()
}

fn skip_ws(text: &str, mut position: usize) -> usize {
    let bytes = text.as_bytes();
    while position < bytes.len() && WHITESPACE.contains(&(bytes[position] as char)) {
        position += 1;
    }
    position
}

fn skip_balanced(text: &str, position: usize, open: char, close: char) -> isize {
    let bytes = text.as_bytes();
    let limit = bytes.len();
    if position >= limit || bytes[position] != open as u8 {
        return position as isize;
    }
    let mut depth = 0i32;
    let mut index = position;
    while index < limit {
        if open == '<' && text[index..].starts_with("=>") {
            index += 2;
            continue;
        }
        if bytes[index] == open as u8 {
            depth += 1;
        }
        if bytes[index] == close as u8 {
            depth -= 1;
        }
        if depth == 0 {
            return (index + 1) as isize;
        }
        index += 1;
    }
    -1
}

fn strip_angles(raw: &str) -> String {
    let mut cleaned = String::with_capacity(raw.len());
    let mut position = 0usize;
    let limit = raw.len();
    while position < limit {
        if raw.as_bytes()[position] != b'<' {
            let character = raw[position..].chars().next().expect("in bounds");
            cleaned.push(character);
            position += character.len_utf8();
            continue;
        }
        let next = skip_balanced(raw, position, '<', '>');
        if next < 0 {
            break;
        }
        position = next as usize;
    }
    cleaned
}

fn parse_extends(raw: &str) -> BTreeSet<String> {
    strip_angles(raw)
        .split(',')
        .filter_map(|part| {
            let token = part.trim().rsplit('.').next().unwrap_or("");
            (!token.is_empty() && IDENTIFIER.is_match(token)).then(|| token.to_string())
        })
        .collect()
}

fn scan_to_brace(text: &str, position: usize) -> isize {
    let bytes = text.as_bytes();
    let limit = bytes.len();
    let mut index = position;
    while index < limit && !matches!(bytes[index], b'{' | b';' | b'=') {
        let next = if bytes[index] == b'<' {
            skip_balanced(text, index, '<', '>')
        } else {
            (index + 1) as isize
        };
        if next < 0 {
            return -1;
        }
        index = next as usize;
    }
    index as isize
}

fn interface_header(text: &str, position: usize) -> Option<(usize, BTreeSet<String>)> {
    let mut position = skip_balanced(text, skip_ws(text, position), '<', '>');
    if position < 0 {
        return None;
    }
    position = skip_ws(text, position as usize) as isize;
    let mut bases = BTreeSet::new();
    if let Some(extends) = EXTENDS.find(&text[position as usize..])
        && extends.start() == 0
    {
        let end = scan_to_brace(text, position as usize + extends.end());
        if end < 0 {
            return None;
        }
        bases = parse_extends(&text[position as usize + extends.end()..end as usize]);
        position = end;
    }
    let position = position as usize;
    (position < text.len() && text.as_bytes()[position] == b'{').then_some((position, bases))
}

fn type_alias_header(text: &str, position: usize) -> Option<(usize, BTreeSet<String>)> {
    let mut position = skip_balanced(text, skip_ws(text, position), '<', '>');
    if position < 0 {
        return None;
    }
    position = skip_ws(text, position as usize) as isize;
    let bytes = text.as_bytes();
    if position < 0 || position as usize >= bytes.len() || bytes[position as usize] != b'=' {
        return None;
    }
    let position = skip_ws(text, position as usize + 1);
    (position < bytes.len() && bytes[position] == b'{').then_some((position, BTreeSet::new()))
}

fn read_field(body: &str, position: usize) -> (Option<String>, usize, bool) {
    let Some(found) = IDENTIFIER.find(&body[position..]) else {
        return (None, position, false);
    };
    if found.start() != 0 {
        return (None, position, false);
    }
    let identifier = found.as_str();
    let end = position + found.end();
    let bytes = body.as_bytes();
    if identifier == "readonly" && end < bytes.len() && WHITESPACE.contains(&(bytes[end] as char)) {
        return (None, skip_ws(body, end), true);
    }
    if identifier == "new" && end < bytes.len() && matches!(bytes[end], b' ' | b'\t' | b'\r' | b'\n' | b'(' | b'<') {
        return (None, end, false);
    }
    let mut current = skip_ws(body, end);
    if current < bytes.len() && bytes[current] == b'?' {
        current = skip_ws(body, current + 1);
    }
    if current < bytes.len() && bytes[current] == b':' {
        return (Some(identifier.to_string()), current + 1, false);
    }
    (None, end, false)
}

fn advance_type_char(
    body: &str,
    position: usize,
    depths: &mut [usize; 4],
    last_character: char,
) -> (usize, bool, char) {
    let bytes = body.as_bytes();
    if body[position..].starts_with("=>") {
        return (position + 2, false, '>');
    }
    let character = body[position..].chars().next().expect("in bounds");
    let open = match character {
        '{' => Some(0),
        '(' => Some(1),
        '[' => Some(2),
        '<' => Some(3),
        _ => None,
    };
    if let Some(slot) = open {
        depths[slot] += 1;
        return (position + character.len_utf8(), false, character);
    }
    let close = match character {
        '}' => Some(0),
        ')' => Some(1),
        ']' => Some(2),
        '>' => Some(3),
        _ => None,
    };
    if let Some(slot) = close {
        depths[slot] = depths[slot].saturating_sub(1);
        return (position + character.len_utf8(), false, character);
    }
    let at_top = depths.iter().all(|depth| *depth == 0);
    if at_top && matches!(character, ';' | ',') {
        return (position + character.len_utf8(), true, character);
    }
    if at_top && character == '\n' {
        let next = skip_ws(body, position + 1);
        let is_continuation = CONTINUATION_PREVIOUS.contains(&last_character)
            || (next < bytes.len() && CONTINUATION_NEXT.contains(&(bytes[next] as char)));
        return (position + character.len_utf8(), !is_continuation, last_character);
    }
    (
        position + character.len_utf8(),
        false,
        if WHITESPACE.contains(&character) {
            last_character
        } else {
            character
        },
    )
}

fn skip_member_separator(body: &str, mut position: usize) -> usize {
    let bytes = body.as_bytes();
    while position < bytes.len() && matches!(bytes[position], b' ' | b'\t' | b'\r' | b'\n' | b';' | b',') {
        position += 1;
    }
    position
}

fn extract_body_fields(body: &str) -> BTreeSet<String> {
    let mut depths = [0usize; 4];
    let mut expecting = true;
    let mut last_character = ' ';
    let mut position = 0usize;
    let limit = body.len();
    let mut fields = BTreeSet::new();
    while position < limit {
        if depths.iter().any(|depth| *depth > 0) || !expecting {
            let (next, next_expecting, next_character) = advance_type_char(body, position, &mut depths, last_character);
            position = next;
            expecting = next_expecting;
            last_character = next_character;
            continue;
        }
        position = skip_member_separator(body, position);
        if position >= limit {
            break;
        }
        if matches!(body.as_bytes()[position], b'(' | b'[' | b'<') {
            expecting = false;
            continue;
        }
        let (name, next, next_expecting) = read_field(body, position);
        position = next;
        expecting = next_expecting;
        if let Some(name) = name {
            fields.insert(name);
            last_character = ':';
        }
    }
    fields
}

fn has_script_type_marker(text: &str) -> bool {
    text.contains("interface ") || text.contains("type ")
}

/// `extract_script_types`.
pub fn extract_script_types(text: &str) -> Vec<ExtractedType> {
    if !has_script_type_marker(text) {
        return Vec::new();
    }
    let cleaned = strip_noise(text);
    let mut extracted = Vec::new();
    for captures in DECLARATION.captures_iter(&cleaned) {
        if captures.get(1).is_some() {
            continue;
        }
        let (Some(kind), Some(name)) = (captures.get(2), captures.get(3)) else {
            continue;
        };
        let end = captures.get(0).map(|found| found.end()).unwrap_or(kind.end());
        let header = if kind.as_str() == "interface" {
            interface_header(&cleaned, end)
        } else {
            type_alias_header(&cleaned, end)
        };
        let Some((brace_start, bases)) = header else {
            continue;
        };
        let brace_end = skip_balanced(&cleaned, brace_start, '{', '}');
        if brace_end < 0 {
            continue;
        }
        let body = &cleaned[brace_start + 1..(brace_end as usize) - 1];
        let fields = extract_body_fields(body);
        if fields.len() < MIN_FIELDS {
            continue;
        }
        let line = cleaned[..kind.start()].matches('\n').count() + 1;
        extracted.push(ExtractedType {
            name: name.as_str().to_string(),
            line,
            fields,
            bases,
        });
    }
    extracted
}

// ---------------------------------------------------------------------------
// Grouping and findings
// ---------------------------------------------------------------------------

fn file_records(path: &str, ecosystem: Ecosystem, root_caches: &Mutex<RootCaches>) -> Vec<TypeRecord> {
    let Some(text) = read_source_text(path) else {
        return Vec::new();
    };
    let has_marker = match ecosystem {
        Ecosystem::Python => has_python_type_marker(&text),
        Ecosystem::TypeScript => has_script_type_marker(&text),
    };
    if !has_marker || is_generated(&text) {
        return Vec::new();
    }
    let raw = match ecosystem {
        Ecosystem::Python => extract_python_types(&text),
        Ecosystem::TypeScript => extract_script_types(&text),
    };
    if raw.is_empty() {
        return Vec::new();
    }
    let manifests = match ecosystem {
        Ecosystem::Python => PY_MANIFESTS,
        Ecosystem::TypeScript => TS_MANIFESTS,
    };
    let mut caches = root_caches.lock().unwrap_or_else(PoisonError::into_inner);
    let root = nearest_manifest_root_with(path, manifests, Some(&mut caches));
    drop(caches);
    raw.into_iter()
        .filter(|record| !is_exempt_name(&record.name))
        .map(|record| TypeRecord {
            path: path.to_string(),
            line: record.line,
            name: record.name,
            fields: record.fields,
            bases: record.bases,
            ecosystem,
            root: root.clone(),
        })
        .collect()
}

fn find_root(parent: &mut [usize], node: usize) -> usize {
    let mut current = node;
    while parent[current] != current {
        parent[current] = parent[parent[current]];
        current = parent[current];
    }
    current
}

fn union_find_groups(count: usize, edges: &[(usize, usize)]) -> Vec<Vec<usize>> {
    let mut parent: Vec<usize> = (0..count).collect();
    for (left, right) in edges {
        let left_root = find_root(&mut parent, *left);
        let right_root = find_root(&mut parent, *right);
        if left_root != right_root {
            parent[right_root] = left_root;
        }
    }
    let mut buckets: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for index in 0..count {
        let root = find_root(&mut parent, index);
        buckets.entry(root).or_default().push(index);
    }
    buckets.into_values().filter(|members| members.len() > 1).collect()
}

fn is_duplicate_pair(
    left: &TypeRecord,
    right: &TypeRecord,
    features: &FxHashMap<String, Option<String>>,
    exact: bool,
) -> bool {
    if left.path == right.path || left.bases != right.bases {
        return false;
    }
    let left_feature = features.get(&left.path).and_then(Option::as_ref);
    let right_feature = features.get(&right.path).and_then(Option::as_ref);
    if let (Some(left_feature), Some(right_feature)) = (left_feature, right_feature)
        && left_feature != right_feature
    {
        return false;
    }
    if exact {
        return true;
    }
    let intersection = left.fields.intersection(&right.fields).count() as f64;
    let union = left.fields.union(&right.fields).count() as f64;
    union > 0.0 && intersection / union >= JACCARD_THRESHOLD
}

fn bucket_edges(
    records: &[TypeRecord],
    indices: &[usize],
    features: &FxHashMap<String, Option<String>>,
    exact: bool,
) -> Vec<(usize, usize)> {
    let mut edges = Vec::new();
    for (position, left) in indices.iter().enumerate() {
        for right in &indices[position + 1..] {
            if is_duplicate_pair(&records[*left], &records[*right], features, exact) {
                edges.push((*left, *right));
            }
        }
    }
    edges
}

fn duplicate_groups(records: &[TypeRecord], features: &FxHashMap<String, Option<String>>) -> Vec<Vec<TypeRecord>> {
    let mut by_name: BTreeMap<(Ecosystem, String, String), Vec<usize>> = BTreeMap::new();
    let mut by_fields: BTreeMap<(Ecosystem, String, BTreeSet<String>), Vec<usize>> = BTreeMap::new();
    for (index, record) in records.iter().enumerate() {
        by_name
            .entry((record.ecosystem, record.root.clone(), record.name.to_lowercase()))
            .or_default()
            .push(index);
        if record.fields.len() >= MIN_RENAMED_FIELDS {
            by_fields
                .entry((record.ecosystem, record.root.clone(), record.fields.clone()))
                .or_default()
                .push(index);
        }
    }
    let mut edges = Vec::new();
    for bucket in by_name.values().filter(|bucket| bucket.len() > 1) {
        edges.extend(bucket_edges(records, bucket, features, false));
    }
    for bucket in by_fields.values().filter(|bucket| bucket.len() > 1) {
        edges.extend(bucket_edges(records, bucket, features, true));
    }
    union_find_groups(records.len(), &edges)
        .into_iter()
        .map(|members| {
            let mut group: Vec<TypeRecord> = members.into_iter().map(|index| records[index].clone()).collect();
            group.sort_by(|left, right| {
                (left.path.as_str(), left.line, left.name.as_str()).cmp(&(
                    right.path.as_str(),
                    right.line,
                    right.name.as_str(),
                ))
            });
            group
        })
        .collect()
}

fn group_finding(group: &[TypeRecord], checked: &FxHashSet<String>) -> Option<Finding> {
    let reported = group.iter().find(|record| checked.contains(&record.path))?;
    let counterparts: Vec<&TypeRecord> = group.iter().filter(|record| record.path != reported.path).collect();
    if counterparts.is_empty() {
        return None;
    }
    let others = counterparts
        .iter()
        .map(|record| format!("{} at {}:{}", record.name, record.path, record.line))
        .collect::<Vec<_>>()
        .join(", ");
    Some(Finding::code(
        reported.path.clone(),
        reported.line,
        CHECK_ID,
        Severity::Warning,
        format!(
            "type {} duplicates {others}; consolidate into one shared definition",
            reported.name
        ),
    ))
}

pub fn check_duplicate_types(paths: &[String]) -> Vec<Finding> {
    if !paths.iter().any(|path| ecosystem_for(path).is_some()) {
        return Vec::new();
    }
    let checked: FxHashSet<String> = paths.iter().cloned().collect();
    let expanded = io::expand_compared_files(paths);
    let root_caches = Mutex::new(RootCaches::default());
    let records: Vec<TypeRecord> = expanded
        .par_iter()
        .filter_map(|path| ecosystem_for(path).map(|ecosystem| (path, ecosystem)))
        .flat_map_iter(|(path, ecosystem)| file_records(path, ecosystem, &root_caches).into_iter())
        .collect();
    if records.len() <= 1 {
        return Vec::new();
    }
    let record_paths: Vec<String> = records.iter().map(|record| record.path.clone()).collect();
    let features = isolated_features(paths, &record_paths);
    let mut findings: Vec<Finding> = duplicate_groups(&records, &features)
        .iter()
        .filter_map(|group| group_finding(group, &checked))
        .collect();
    findings.sort_by(|left, right| {
        (
            left.path.as_str(),
            left.line,
            left.check_id.as_str(),
            left.message.as_str(),
        )
            .cmp(&(
                right.path.as_str(),
                right.line,
                right.check_id.as_str(),
                right.message.as_str(),
            ))
    });
    findings
}

fn run_duplicate_types(context: &PathCheckContext<'_>) -> Vec<Finding> {
    check_duplicate_types(context.files)
}

pub const CHECK: PathCheck = PathCheck {
    check_id: CHECK_ID,
    title: "Duplicate Type and Model Definitions",
    summary: SUMMARY,
    run: run_duplicate_types,
};

#[cfg(test)]
mod tests {
    use super::*;

    const TS_USER_A: &str = "// interface Fake { a: string; b: string; c: string }\nexport interface User {\n  readonly id: string;\n  email: string;\n  role:\n    | \"admin\"\n    | \"member\"\n  profile?: {\n    avatar: string;\n    bio: string;\n  };\n  format(): string;\n}\n";
    const TS_USER_B: &str =
        "export type User = {\n  id: string\n  email: string\n  role: string\n  profile?: Record<string, string>\n}\n";
    const PY_ORDER_A: &str = "from pydantic import BaseModel\nfrom typing import ClassVar\n\nclass OrderSummary(BaseModel):\n    SCHEMA_VERSION: ClassVar[int] = 1\n    _cache: str = \"\"\n    order_id: str\n    customer_id: str\n    total_cents: int\n    currency: str\n";
    const PY_ORDER_B: &str = "from dataclasses import dataclass\n\n@dataclass\nclass OrderSummary:\n    order_id: str\n    customer_id: str\n    total_cents: int\n    currency: str\n";

    fn renamed_five(name: &str) -> String {
        format!(
            "from typing import TypedDict\n\nclass {name}(TypedDict):\n    id: str\n    email: str\n    name: str\n    role: str\n    created_at: str\n"
        )
    }

    #[test]
    fn typescript_interface_and_alias_fields_are_extracted() {
        let first = extract_script_types(TS_USER_A);
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].name, "User");
        assert_eq!(first[0].line, 2);
        assert_eq!(
            first[0].fields,
            ["email", "id", "role"].into_iter().map(str::to_string).collect()
        );
        let second = extract_script_types(TS_USER_B);
        assert_eq!(second[0].line, 1);
        assert_eq!(second[0].fields.len(), 4);
    }

    #[test]
    fn python_models_cover_basemodel_dataclass_and_typeddict() {
        let first = extract_python_types(PY_ORDER_A);
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].name, "OrderSummary");
        assert_eq!(first[0].line, 4);
        assert_eq!(first[0].fields.len(), 4);
        let second = extract_python_types(PY_ORDER_B);
        assert_eq!(second.len(), 1);
        assert_eq!(second[0].bases, BTreeSet::new());
        let renamed = extract_python_types(&renamed_five("UserRecord"));
        assert_eq!(renamed[0].fields.len(), 5);
    }

    #[test]
    fn base_settings_and_generic_names_are_exempt() {
        let settings = "from pydantic_settings import BaseSettings\n\nclass AppSettings(BaseSettings):\n    a: str\n    b: str\n    c: str\n";
        assert!(extract_python_types(settings).is_empty());
        for name in ["ButtonProps", "AppState", "AuthContext", "Payload", "OrderPayload"] {
            assert_eq!(is_exempt_name(name), name != "OrderPayload", "{name}");
        }
    }

    #[test]
    fn renamed_four_fields_and_low_jaccard_do_not_group() {
        let make = |path: &str, name: &str, fields: &[&str]| TypeRecord {
            path: path.to_string(),
            line: 1,
            name: name.to_string(),
            fields: fields.iter().map(|field| (*field).to_string()).collect(),
            bases: BTreeSet::new(),
            ecosystem: Ecosystem::TypeScript,
            root: "/repo".to_string(),
        };
        let records = vec![
            make("a.ts", "AlphaModel", &["id", "email", "name", "role"]),
            make("b.ts", "BetaModel", &["id", "email", "name", "role"]),
            make("c.ts", "Account", &["id", "email", "plan"]),
            make("d.ts", "Account", &["id", "balance", "currency"]),
        ];
        let features = FxHashMap::default();
        assert!(duplicate_groups(&records, &features).is_empty());
    }

    #[test]
    fn jaccard_and_exact_field_groups_are_detected() {
        let make = |path: &str, name: &str, fields: &[&str]| TypeRecord {
            path: path.to_string(),
            line: 1,
            name: name.to_string(),
            fields: fields.iter().map(|field| (*field).to_string()).collect(),
            bases: BTreeSet::new(),
            ecosystem: Ecosystem::Python,
            root: "/repo".to_string(),
        };
        let records = vec![
            make(
                "a.py",
                "OrderSummary",
                &["order_id", "customer_id", "total_cents", "currency"],
            ),
            make(
                "b.py",
                "OrderSummary",
                &["order_id", "customer_id", "total_cents", "currency"],
            ),
            make("c.py", "UserRecord", &["id", "email", "name", "role", "created_at"]),
            make("d.py", "UserDTO", &["id", "email", "name", "role", "created_at"]),
        ];
        let features = FxHashMap::default();
        let groups = duplicate_groups(&records, &features);
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0][0].path, "a.py");
        assert_eq!(groups[1][0].path, "c.py");
    }

    #[test]
    fn distinct_bases_and_isolated_features_are_exempt() {
        let make = |path: &str, name: &str, bases: &[&str]| TypeRecord {
            path: path.to_string(),
            line: 1,
            name: name.to_string(),
            fields: ["id", "total", "paid"].into_iter().map(str::to_string).collect(),
            bases: bases.iter().map(|base| (*base).to_string()).collect(),
            ecosystem: Ecosystem::TypeScript,
            root: "/repo".to_string(),
        };
        let features = FxHashMap::default();
        let distinct = vec![make("a.ts", "Invoice", &["BaseA"]), make("b.ts", "Invoice", &["BaseB"])];
        assert!(duplicate_groups(&distinct, &features).is_empty());
        let isolated = vec![make("a.ts", "Invoice", &[]), make("b.ts", "Invoice", &[])];
        let features = FxHashMap::from_iter([
            ("a.ts".to_string(), Some("features/alpha".to_string())),
            ("b.ts".to_string(), Some("features/beta".to_string())),
        ]);
        assert!(duplicate_groups(&isolated, &features).is_empty());
    }

    #[test]
    fn path_ecosystems_follow_suffixes_and_exemptions() {
        assert_eq!(ecosystem_for("src/a.ts"), Some(Ecosystem::TypeScript));
        assert_eq!(ecosystem_for("src/a.py"), Some(Ecosystem::Python));
        for path in [
            "src/a.d.ts",
            "src/a.d.mts",
            "src/a.stories.tsx",
            "src/a.test.ts",
            "tests/a.ts",
            "migrations/a.ts",
            "generated/a.ts",
            "stories/a.ts",
            "fixtures/a.ts",
            "examples/a.ts",
            "scripts/a.ts",
            "src/plain.js",
            "conftest.py",
        ] {
            assert_eq!(ecosystem_for(path), None, "{path}");
        }
    }
}
