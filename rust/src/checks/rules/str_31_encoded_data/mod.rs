mod literals;
mod rust;
mod rust_bindings;
mod rust_literals;
mod rust_records;
mod rust_values;
#[cfg(test)]
mod tests;
mod values;
use crate::checks::definitions::{CheckLanguages, FileCheck, FileVisitor, FindingScope, NodeVisitor, VisitorFileCheck};
#[cfg(test)]
use crate::checks::rules::RustCoverage;
use crate::reports::findings::Finding;
use crate::syntax::parsing::typed_subtree_nodes;
use crate::syntax::python_calls::local_name;
use crate::syntax::python_scopes::{ancestors, own_nodes, parameters};
use crate::syntax::{Language, ParsedFile, children_by_field};
use rustc_hash::FxHashMap;
use tree_sitter::Node;

type Bindings<'tree> = FxHashMap<String, Option<Node<'tree>>>;
type Scopes<'tree> = FxHashMap<Node<'tree>, Bindings<'tree>>;
const MIN_RECORDS: usize = 5;
const MIN_ENTRIES: usize = 10;
const MIN_LENGTH: usize = 100;
const MAX_DEPTH: usize = 12;
const MAX_STRING_LENGTH: usize = 1_000_000;
const DECODERS: &[&str] = &["json.loads", "orjson.loads", "ujson.loads", "simplejson.loads"];
const BOUNDARIES: &[&str] = &[
    "function_definition",
    "lambda",
    "class_definition",
    "list_comprehension",
    "set_comprehension",
    "dictionary_comprehension",
    "generator_expression",
];
const TARGETS: &[&str] = &["assignment", "augmented_assignment", "for_statement", "for_in_clause"];

pub const CHECK: VisitorFileCheck = VisitorFileCheck {
    check: FileCheck {
        check_id: "STR-31",
        anchor: FindingScope::Line,
        title: "Encoded Data Structures",
        summary: concat!(
            "Outside tests, static JSON objects/arrays decoded at runtime (Python json/orjson/ujson/simplejson loads, ",
            "model_validate_json, validate_json; Rust serde_json::from_str/from_slice), delimiter-packed strings split ",
            "into records (.split()/.lines()), and Rust arrays/vec![] of 5+ repeated delimiter-encoded positional string ",
            "records."
        ),
        languages: CheckLanguages::PythonAndRust,
        run: check_encoded_data,
    },
    visitor: NodeVisitor::Stateful {
        kinds: visitor_kinds,
        start: start_visitor,
    },
};

#[cfg(test)]
pub const RUST_COVERAGE: Option<RustCoverage> = Some(RustCoverage::production(
    "src/encoded.rs",
    "fn config() -> serde_json::Value {\n    serde_json::from_str(r#\"{\"host\":\"localhost\",\"port\":8080}\"#).unwrap()\n}\n",
));

fn assigned_value<'tree>(node: Node<'tree>, body: Option<Node<'tree>>) -> Option<Node<'tree>> {
    let mut statement = node.parent();
    if statement.is_some_and(|parent| parent.kind() == "expression_statement") {
        statement = statement.and_then(|parent| parent.parent());
    }
    if node.kind() != "assignment" || statement != body {
        return None;
    }
    node.child_by_field_name("right")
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
    vec![(parsed.node_text(left).to_string(), assigned_value(node, body))]
}
fn writes<'tree>(
    parsed: &ParsedFile,
    node: Node<'tree>,
    body: Option<Node<'tree>>,
) -> Vec<(String, Option<Node<'tree>>)> {
    match node.kind() {
        kind if TARGETS.contains(&kind) => assignment_writes(parsed, node, body),
        "named_expression" | "function_definition" | "class_definition" => vec![(
            node.child_by_field_name("name")
                .map_or("", |name| parsed.node_text(name))
                .to_string(),
            None,
        )],
        "import_statement" | "import_from_statement" => children_by_field(node, "name")
            .into_iter()
            .map(|name| (local_name(&parsed.text, name), None))
            .collect(),
        "as_pattern_target" | "global_statement" | "nonlocal_statement" | "delete_statement" => {
            typed_subtree_nodes(node, &["identifier"])
                .into_iter()
                .map(|name| (parsed.node_text(name).to_string(), None))
                .collect()
        }
        _ => Vec::new(),
    }
}
fn insert_write<'tree>(result: &mut Bindings<'tree>, name: String, value: Option<Node<'tree>>) {
    result.entry(name).and_modify(|old| *old = None).or_insert(value);
}
fn bindings<'tree>(parsed: &ParsedFile, scope: Node<'tree>) -> Bindings<'tree> {
    let mut result: Bindings<'tree> = parameters(&parsed.text, scope)
        .into_keys()
        .map(|name| (name, None))
        .collect();
    let body = if scope.kind() == "module" {
        Some(scope)
    } else {
        scope.child_by_field_name("body")
    };
    for node in own_nodes(scope, BOUNDARIES, None) {
        for (name, value) in writes(parsed, node, body) {
            insert_write(&mut result, name, value);
        }
    }
    result
}
fn scope_value<'tree>(
    parsed: &ParsedFile,
    node: Node<'tree>,
    scope: Node<'tree>,
    scopes: &mut Scopes<'tree>,
) -> Option<Option<Node<'tree>>> {
    let scope_bindings = scopes.entry(scope).or_insert_with(|| bindings(parsed, scope));
    let value = scope_bindings.get(parsed.node_text(node))?;
    Some((*value).filter(|value| value.end_byte() <= node.start_byte()))
}
pub(super) fn lookup<'tree>(parsed: &ParsedFile, node: Node<'tree>, scopes: &mut Scopes<'tree>) -> Option<Node<'tree>> {
    for scope in ancestors(node) {
        if scope.kind() != "module" && !BOUNDARIES.contains(&scope.kind()) {
            continue;
        }
        if matches!(scope.kind(), "class_definition" | "lambda") {
            return None;
        }
        if let Some(value) = scope_value(parsed, node, scope, scopes) {
            return value;
        }
    }
    None
}
fn visitor_kinds(language: Language) -> &'static [&'static str] {
    match language {
        Language::Rust => &["call_expression", "array_expression", "macro_invocation"],
        Language::Python => &["call"],
        _ => &[],
    }
}

fn start_visitor<'a>(parsed: &'a ParsedFile) -> Option<Box<dyn FileVisitor<'a> + 'a>> {
    if parsed.language.is_rust() {
        return rust::start_rust_visitor(parsed);
    }
    values::start_python_visitor(parsed)
}

fn check_encoded_data(parsed: &ParsedFile) -> Vec<Finding> {
    CHECK.visitor.run(parsed)
}
