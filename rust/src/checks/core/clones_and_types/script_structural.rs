//! STR-22 JS/TS structural extraction.
//!
//! Port of `structural_clones/script_shapes.py` and `script_scope.py`: local
//! bindings and parameters are alpha-normalized, while free names, callees,
//! object keys, operators, literals, JSX tags, and explicit types stay intact.

use std::collections::{HashMap, HashSet};

use rayon::prelude::*;
use rustc_hash::FxHashMap;
use tree_sitter::Node;

use crate::files::classification::is_generated;
use crate::reports::findings::{Finding, Severity};
use crate::reports::outcomes::{CloneBlockRecord, Outcome};
use crate::syntax::{Language, ParsedFile, parse_file, parsing::function_name};

use super::io;
use super::script_clone::{SYNTAX_RECOVERY_REASON, is_parse_failure};
use super::script_shapes::{
    IGNORED, OWN_BOUNDARIES, SCRIPT_FUNCTIONS, STATEMENTS, collect_script_functions, long_script_bodies,
    serialize_body, table_for,
};
use super::structural::{
    MINIMUM_FLAT_STATEMENTS, MINIMUM_STATEMENTS, StructuralBody, decode_record, encode_record, group_structural_clones,
    hash_parts, sha256_hex,
};

const JSX_ELEMENT_KINDS: &[&str] = &["jsx_opening_element", "jsx_closing_element", "jsx_self_closing_element"];
const FOR_LOOP_KINDS: &[&str] = &["for_statement", "for_in_statement"];
const CONTROL_FLOW_KINDS: &[&str] = &[
    "if_statement",
    "for_statement",
    "for_in_statement",
    "while_statement",
    "do_statement",
    "try_statement",
    "switch_statement",
    "ternary_expression",
];
const NESTED_FUNCTIONS: &[&str] = SCRIPT_FUNCTIONS;
const SCOPE_STOP: &[&str] = &[
    "function_definition",
    "function_declaration",
    "generator_function_declaration",
    "method_definition",
    "lambda",
    "arrow_function",
    "function_expression",
    "generator_function",
    "class_declaration",
    "class",
];
const MAX_DEPTH: usize = 2000;

fn node_bytes(content: &[u8], node: Node<'_>) -> String {
    content
        .get(node.byte_range())
        .map(|slice| String::from_utf8_lossy(slice).into_owned())
        .unwrap_or_default()
}

fn named_children<'a>(node: Node<'a>) -> Vec<Node<'a>> {
    let mut cursor = node.walk();
    node.named_children(&mut cursor).collect()
}

fn compound_pattern(content: &[u8], node: Node<'_>, names: &mut Vec<String>) -> String {
    match node.kind() {
        "pair_pattern" => {
            let key = node.child_by_field_name("key");
            let value = node.child_by_field_name("value");
            let key_text = key.map(|key| node_bytes(content, key)).unwrap_or_default();
            let value_text = value
                .map(|value| pattern_shape(content, value, names))
                .unwrap_or_default();
            format!("{key_text}:{value_text}")
        }
        "object_assignment_pattern" => node
            .child_by_field_name("left")
            .map(|left| format!("{}=", pattern_shape(content, left, names)))
            .unwrap_or_default(),
        "object_pattern" => {
            let parts: Vec<String> = named_children(node)
                .into_iter()
                .map(|child| pattern_shape(content, child, names))
                .collect();
            format!("{{{}}}", parts.join(","))
        }
        "array_pattern" => {
            let parts: Vec<String> = named_children(node)
                .into_iter()
                .map(|child| pattern_shape(content, child, names))
                .collect();
            format!("[{}]", parts.join(","))
        }
        "rest_pattern" => {
            let target = named_children(node).into_iter().next();
            let inner = target
                .map(|target| pattern_shape(content, target, names))
                .unwrap_or_default();
            format!("...{inner}")
        }
        kind => kind.to_string(),
    }
}

fn pattern_shape(content: &[u8], node: Node<'_>, names: &mut Vec<String>) -> String {
    match node.kind() {
        "identifier" => {
            let text = node_bytes(content, node);
            if text == "this" {
                return String::from("this");
            }
            names.push(text);
            format!("p{}", names.len() - 1)
        }
        "shorthand_property_identifier_pattern" => {
            let text = node_bytes(content, node);
            names.push(text.clone());
            format!("{text}:p{}", names.len() - 1)
        }
        "required_parameter" | "optional_parameter" => {
            let inner = node
                .child_by_field_name("pattern")
                .map(|pattern| pattern_shape(content, pattern, names))
                .unwrap_or_default();
            let suffix = if node.kind() == "optional_parameter" { "?" } else { "" };
            format!("{inner}{suffix}")
        }
        "assignment_pattern" => node
            .child_by_field_name("left")
            .map(|left| format!("{}=", pattern_shape(content, left, names)))
            .unwrap_or_default(),
        _ => compound_pattern(content, node, names),
    }
}

fn extract_params(content: &[u8], function: Node<'_>) -> (Vec<String>, String) {
    let is_async = (0..function.child_count()).any(|index| {
        function
            .child(index)
            .is_some_and(|child| !child.is_named() && node_bytes(content, child) == "async")
    });
    let is_generator = function.kind().contains("generator")
        || (0..function.child_count()).any(|index| {
            function
                .child(index)
                .is_some_and(|child| !child.is_named() && node_bytes(content, child) == "*")
        });
    let mut names = Vec::new();
    let shapes: Vec<String> = if let Some(formal) = function.child_by_field_name("parameters") {
        named_children(formal)
            .into_iter()
            .map(|child| pattern_shape(content, child, &mut names))
            .collect()
    } else if let Some(single) = function.child_by_field_name("parameter") {
        vec![pattern_shape(content, single, &mut names)]
    } else {
        Vec::new()
    };
    let prefix = format!(
        "{}:{}",
        if is_async { "async" } else { "sync" },
        if is_generator { "gen" } else { "fn" }
    );
    (names, format!("{prefix}({})", shapes.join(",")))
}

fn collect_pattern_names(content: &[u8], node: Option<Node<'_>>) -> HashSet<String> {
    let Some(node) = node else {
        return HashSet::new();
    };
    let mut names = Vec::new();
    let _ = pattern_shape(content, node, &mut names);
    names.into_iter().collect()
}

fn declarator_names(content: &[u8], declaration: Node<'_>) -> HashSet<String> {
    named_children(declaration)
        .into_iter()
        .filter(|child| child.kind() == "variable_declarator")
        .flat_map(|child| collect_pattern_names(content, child.child_by_field_name("name")))
        .collect()
}

fn decl_names(content: &[u8], node: Node<'_>, lexical_only: bool) -> HashSet<String> {
    let kind = node.kind();
    if kind == "lexical_declaration" || (!lexical_only && kind == "variable_declaration") {
        return declarator_names(content, node);
    }
    if kind == "for_in_statement"
        && let Some(decl_kind) = node.child_by_field_name("kind")
        && (!lexical_only || node_bytes(content, decl_kind) != "var")
    {
        return collect_pattern_names(content, node.child_by_field_name("left"));
    }
    if matches!(kind, "function_declaration" | "generator_function_declaration") && !lexical_only {
        return node
            .child_by_field_name("name")
            .filter(|name| name.kind() == "identifier")
            .map(|name| HashSet::from([node_bytes(content, name)]))
            .unwrap_or_default();
    }
    if kind == "class_declaration" {
        return node
            .child_by_field_name("name")
            .filter(|name| name.kind() == "identifier")
            .map(|name| HashSet::from([node_bytes(content, name)]))
            .unwrap_or_default();
    }
    HashSet::new()
}

fn next_scope_children(node: Node<'_>) -> Vec<Node<'_>> {
    if SCOPE_STOP.contains(&node.kind()) || node.kind() == "catch_clause" {
        return Vec::new();
    }
    if node.kind() == "statement_block" {
        return named_children(node)
            .into_iter()
            .filter(|child| child.kind() != "lexical_declaration")
            .collect();
    }
    named_children(node)
}

fn collect_function_locals(content: &[u8], body: Node<'_>) -> HashSet<String> {
    let mut found = HashSet::new();
    let mut pending: Vec<Node<'_>> = named_children(body);
    while let Some(node) = pending.pop() {
        found.extend(decl_names(content, node, false));
        pending.extend(next_scope_children(node));
    }
    found
}

fn collect_block_lexical_locals(content: &[u8], block: Node<'_>) -> HashSet<String> {
    named_children(block)
        .into_iter()
        .filter(|child| matches!(child.kind(), "lexical_declaration" | "class_declaration"))
        .flat_map(|child| decl_names(content, child, true))
        .collect()
}

fn collect_for_loop_locals(content: &[u8], node: Node<'_>) -> HashSet<String> {
    if node.kind() == "for_in_statement" {
        return decl_names(content, node, true);
    }
    let Some(initializer) = node.child_by_field_name("initializer") else {
        return HashSet::new();
    };
    if initializer.kind() != "lexical_declaration" {
        return HashSet::new();
    }
    declarator_names(content, initializer)
}

/// `qualifies_script_complexity`: six statements with control flow, or eight.
pub fn qualifies_script_complexity(body: Node<'_>) -> bool {
    let mut count = 0usize;
    let mut has_branch = false;
    let mut pending: Vec<Node<'_>> = named_children(body);
    while let Some(node) = pending.pop() {
        let kind = node.kind();
        if kind.ends_with("_statement") || STATEMENTS.contains(&kind) {
            count += 1;
        }
        if CONTROL_FLOW_KINDS.contains(&kind) {
            has_branch = true;
        }
        if (has_branch && count >= MINIMUM_STATEMENTS) || count >= MINIMUM_FLAT_STATEMENTS {
            return true;
        }
        if !OWN_BOUNDARIES.contains(&kind) {
            pending.extend(named_children(node));
        }
    }
    false
}

struct ScriptScopeData {
    params: HashMap<String, String>,
    locals_pool: HashSet<String>,
    parent: Option<usize>,
    assigned: HashMap<String, String>,
}

struct ScriptEmitter<'a> {
    content: &'a [u8],
    scopes: Vec<ScriptScopeData>,
    out: Vec<String>,
    used: Vec<String>,
    seen: HashSet<String>,
}

impl<'a> ScriptEmitter<'a> {
    fn new(content: &'a [u8], header: String) -> Self {
        Self {
            content,
            scopes: Vec::new(),
            out: vec![header],
            used: Vec::new(),
            seen: HashSet::new(),
        }
    }

    fn resolve(&mut self, scope: Option<usize>, name: &str) -> Option<String> {
        let mut current = scope;
        while let Some(id) = current {
            if let Some(slot) = self.scopes[id].params.get(name) {
                let slot = slot.clone();
                self.mark_used(name, &slot);
                return Some(slot);
            }
            if self.scopes[id].locals_pool.contains(name) {
                let slot = match self.scopes[id].assigned.get(name) {
                    Some(slot) => slot.clone(),
                    None => {
                        let slot = format!("S{id}:v{}", self.scopes[id].assigned.len());
                        self.scopes[id].assigned.insert(name.to_string(), slot.clone());
                        slot
                    }
                };
                self.mark_used(name, &slot);
                return Some(slot);
            }
            current = self.scopes[id].parent;
        }
        None
    }

    fn mark_used(&mut self, name: &str, slot: &str) {
        if self.seen.insert(slot.to_string()) {
            self.used.push(name.to_string());
        }
    }

    fn push_scope(
        &mut self,
        params: HashMap<String, String>,
        locals_pool: HashSet<String>,
        parent: Option<usize>,
    ) -> usize {
        let id = self.scopes.len();
        self.scopes.push(ScriptScopeData {
            params,
            locals_pool,
            parent,
            assigned: HashMap::new(),
        });
        id
    }

    fn emit_identifier(&mut self, node: Node<'_>, scope: Option<usize>) {
        let raw = node_bytes(self.content, node);
        let token = match self.resolve(scope, &raw) {
            Some(slot) => format!("V:{slot}"),
            None => format!("F:{raw}"),
        };
        self.out.push(token);
    }

    fn emit_shorthand(&mut self, node: Node<'_>, pair_kind: &str, scope: Option<usize>) {
        let raw = node_bytes(self.content, node);
        let value = match self.resolve(scope, &raw) {
            Some(slot) => format!("V:{slot}"),
            None => format!("F:{raw}"),
        };
        self.out.push(format!("({pair_kind}"));
        self.out.push(format!("(property_identifier:{raw})"));
        self.out.push(String::from("(:::)"));
        self.out.push(value);
        self.out.push(String::from(")"));
    }

    fn emit_children(&mut self, node: Node<'_>, scope: Option<usize>, depth: usize) {
        let mut cursor = node.walk();
        let children: Vec<Node<'_>> = node.children(&mut cursor).collect();
        for child in children {
            if !IGNORED.contains(&child.kind()) {
                self.emit(child, scope, false, depth + 1);
            }
        }
    }

    fn emit_jsx(&mut self, node: Node<'_>, scope: Option<usize>, depth: usize) {
        let name = node.child_by_field_name("name");
        self.out.push(format!("({}", node.kind()));
        let mut cursor = node.walk();
        let children: Vec<Node<'_>> = node.children(&mut cursor).collect();
        for child in children {
            if IGNORED.contains(&child.kind()) {
                continue;
            }
            if name.is_some_and(|name| name.id() == child.id()) {
                self.out.push(format!("(jsx_tag:{})", node_bytes(self.content, child)));
            } else {
                self.emit(child, scope, false, depth + 1);
            }
        }
        self.out.push(String::from(")"));
    }

    fn emit_catch(&mut self, node: Node<'_>, scope: Option<usize>, depth: usize) {
        let bound = collect_pattern_names(self.content, node.child_by_field_name("parameter"));
        let child = self.push_scope(HashMap::new(), bound, scope);
        self.out.push(String::from("(catch_clause"));
        self.emit_children(node, Some(child), depth);
        self.out.push(String::from(")"));
    }

    fn emit_for_loop(&mut self, node: Node<'_>, scope: Option<usize>, depth: usize) {
        let bound = collect_for_loop_locals(self.content, node);
        let loop_scope = if bound.is_empty() {
            scope
        } else {
            Some(self.push_scope(HashMap::new(), bound, scope))
        };
        self.out.push(format!("({}", node.kind()));
        self.emit_children(node, loop_scope, depth);
        self.out.push(String::from(")"));
    }

    fn emit_nested_function(&mut self, node: Node<'_>, scope: Option<usize>, depth: usize) {
        let (param_names, header) = extract_params(self.content, node);
        let body = node.child_by_field_name("body");
        let id = self.scopes.len();
        let params: HashMap<String, String> = param_names
            .iter()
            .enumerate()
            .map(|(index, name)| (name.clone(), format!("S{id}:p{index}")))
            .collect();
        let mut locals_pool = body
            .map(|body| collect_function_locals(self.content, body))
            .unwrap_or_default();
        locals_pool.retain(|name| !params.contains_key(name));
        let child = self.push_scope(params, locals_pool, scope);
        self.out.push(format!("({}:{header}", node.kind()));
        if let Some(name) = node.child_by_field_name("name")
            && name.kind() == "identifier"
        {
            self.emit_identifier(name, scope);
        }
        if let Some(body) = body {
            self.emit(body, Some(child), true, depth + 1);
        }
        self.out.push(String::from(")"));
    }

    fn emit_class(&mut self, node: Node<'_>, scope: Option<usize>, depth: usize) {
        self.out.push(format!("({}", node.kind()));
        let name = node.child_by_field_name("name");
        if let Some(name) = name
            && name.kind() == "identifier"
        {
            self.emit_identifier(name, scope);
        }
        let mut cursor = node.walk();
        let children: Vec<Node<'_>> = node.children(&mut cursor).collect();
        for child in children {
            if IGNORED.contains(&child.kind()) || name.is_some_and(|name| name.id() == child.id()) {
                continue;
            }
            self.emit(child, None, false, depth + 1);
        }
        self.out.push(String::from(")"));
    }

    fn emit_block(&mut self, node: Node<'_>, scope: Option<usize>, depth: usize) {
        let block_locals = collect_block_lexical_locals(self.content, node);
        let block_scope = if block_locals.is_empty() {
            scope
        } else {
            Some(self.push_scope(HashMap::new(), block_locals, scope))
        };
        self.out.push(String::from("(statement_block"));
        self.emit_children(node, block_scope, depth);
        self.out.push(String::from(")"));
    }

    fn emit(&mut self, node: Node<'_>, scope: Option<usize>, is_root_block: bool, depth: usize) {
        if depth > MAX_DEPTH {
            self.out.push(String::from("..."));
            return;
        }
        let kind = node.kind();
        if kind == "comment" {
            return;
        }
        if kind == "identifier" {
            self.emit_identifier(node, scope);
            return;
        }
        if matches!(
            kind,
            "shorthand_property_identifier" | "shorthand_property_identifier_pattern"
        ) {
            let pair_kind = if kind == "shorthand_property_identifier" {
                "pair"
            } else {
                "pair_pattern"
            };
            self.emit_shorthand(node, pair_kind, scope);
            return;
        }
        if JSX_ELEMENT_KINDS.contains(&kind) {
            self.emit_jsx(node, scope, depth);
            return;
        }
        if kind == "catch_clause" {
            self.emit_catch(node, scope, depth);
            return;
        }
        if FOR_LOOP_KINDS.contains(&kind) {
            self.emit_for_loop(node, scope, depth);
            return;
        }
        if NESTED_FUNCTIONS.contains(&kind) {
            self.emit_nested_function(node, scope, depth);
            return;
        }
        if matches!(kind, "class_declaration" | "class") {
            self.emit_class(node, scope, depth);
            return;
        }
        if kind == "statement_block" && !is_root_block && scope.is_some() {
            self.emit_block(node, scope, depth);
            return;
        }
        let mut has_children = false;
        for index in 0..node.child_count() {
            if let Some(child) = node.child(index)
                && !IGNORED.contains(&child.kind())
            {
                has_children = true;
                break;
            }
        }
        if !has_children {
            self.out.push(format!("({kind}:{})", node_bytes(self.content, node)));
            return;
        }
        self.out.push(format!("({kind}"));
        self.emit_children(node, scope, depth);
        self.out.push(String::from(")"));
    }
}

fn record_for(
    function: Node<'_>,
    body: Node<'_>,
    language: Language,
    content: &[u8],
    text: &str,
) -> Option<CloneBlockRecord> {
    if !qualifies_script_complexity(body) {
        return None;
    }
    let (param_names, header) = extract_params(content, function);
    let mut emitter = ScriptEmitter::new(content, header);
    let id = emitter.scopes.len();
    let params: HashMap<String, String> = param_names
        .iter()
        .enumerate()
        .map(|(index, name)| (name.clone(), format!("S{id}:p{index}")))
        .collect();
    let locals_pool: HashSet<String> = collect_function_locals(content, body)
        .into_iter()
        .filter(|name| !params.contains_key(name))
        .collect();
    let scope = emitter.push_scope(params, locals_pool, None);
    emitter.emit(body, Some(scope), true, 0);
    let structural_hash = hash_parts(&emitter.out);
    let exact_hash = sha256_hex(&serialize_body(body, content, table_for(language)));
    Some(encode_record(
        function.start_position().row + 1,
        &structural_hash,
        &exact_hash,
        function_name(text, function),
        &emitter.used,
    ))
}

/// `script_structural_from_functions`.
pub fn script_structural_from_functions(
    functions: &[Node<'_>],
    language: Language,
    content: &[u8],
    text: &str,
    full_count: bool,
) -> Vec<CloneBlockRecord> {
    let table = table_for(language);
    let mut longs = long_script_bodies(functions, table, full_count);
    if longs.len() > 1 {
        longs.sort_by_key(|(function, _)| (function.start_byte(), std::cmp::Reverse(function.end_byte())));
    }
    longs
        .into_iter()
        .filter_map(|(function, body)| record_for(function, body, language, content, text))
        .collect()
}

/// Extracted `structural_blocks` for one parsed JS/TS file (worker parity:
/// `full_count=false`).
pub fn extract_script_structural_blocks(parsed: &ParsedFile) -> Vec<CloneBlockRecord> {
    let functions = collect_script_functions(parsed.root());
    script_structural_from_functions(&functions, parsed.language, parsed.bytes(), &parsed.text, false)
}

/// `script_structural_records` for an already parsed tree.
pub fn records_from_tree(language: Language, root: Node<'_>, content: &[u8], text: &str) -> Vec<CloneBlockRecord> {
    let functions = collect_script_functions(root);
    script_structural_from_functions(&functions, language, content, text, false)
}

enum PathResult {
    Records(Vec<CloneBlockRecord>),
    Failure(String),
}

fn script_result(path: &str, outcome: Option<&Outcome>) -> PathResult {
    if let Some(Outcome::Checked(checked)) = outcome {
        return PathResult::Records(checked.structural_blocks.clone());
    }
    if let Some(Outcome::Skipped(reason)) = outcome
        && reason == "generated file"
        && io::has_generated_header(path)
    {
        return PathResult::Records(Vec::new());
    }
    if let Some(Outcome::Unchecked(reason)) = outcome
        && is_parse_failure(reason)
    {
        return PathResult::Failure(SYNTAX_RECOVERY_REASON.to_string());
    }
    let raw = match std::fs::read(path) {
        Ok(raw) => raw,
        Err(error) => return PathResult::Failure(format!("clone extraction failed: {error}")),
    };
    if raw.is_empty() {
        return PathResult::Records(Vec::new());
    }
    let text = match String::from_utf8(raw) {
        Ok(text) => text,
        Err(error) => String::from_utf8_lossy(error.as_bytes()).into_owned(),
    };
    if is_generated(&text) {
        return PathResult::Records(Vec::new());
    }
    let Some(language) = Language::from_path(std::path::Path::new(path)) else {
        return PathResult::Failure("clone extraction has no JS/TS grammar for this path".to_string());
    };
    // Parse through `parse_file` so constructs that need the compatibility retry
    // (`export type *`, `typeof import(...)`, JSX entities) do not surface as
    // false verification gaps.
    let Ok(parsed) = parse_file(path.to_string(), text, language, false) else {
        return PathResult::Failure("clone extraction failed: the parser returned no tree".to_string());
    };
    if parsed.root().has_error() {
        return PathResult::Failure(SYNTAX_RECOVERY_REASON.to_string());
    }
    PathResult::Records(records_from_tree(language, parsed.root(), parsed.bytes(), &parsed.text))
}

/// `script_structural_groups`: structural groups plus parse-failure findings.
pub fn script_structural_groups(
    paths: &[String],
    outcomes: &FxHashMap<String, Outcome>,
) -> (Vec<Vec<StructuralBody>>, Vec<Finding>) {
    if paths.is_empty() {
        return (Vec::new(), Vec::new());
    }
    let mut results: Vec<(String, PathResult)> = paths
        .par_iter()
        .map(|path| (path.clone(), script_result(path, outcomes.get(path))))
        .collect();
    results.sort_by(|left, right| left.0.cmp(&right.0));
    let mut bodies = Vec::new();
    let mut failures = Vec::new();
    for (path, result) in results {
        match result {
            PathResult::Failure(reason) => {
                failures.push(Finding::verification(path, 1, "STR-22", Severity::Error, reason))
            }
            PathResult::Records(records) => {
                bodies.extend(
                    records
                        .into_iter()
                        .filter_map(|(line, payload)| decode_record(&path, line, &payload)),
                );
            }
        }
    }
    (group_structural_clones(bodies), failures)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::syntax::ParsedFile;

    const INVOICE_FN: &str = "export function settleInvoice(invoice) {\n  let total = 0;\n  for (const line of invoice.lines) {\n    if (line.refunded) {\n      continue;\n    }\n    total += line.amount;\n  }\n  invoice.total = total;\n  return total;\n}\n";
    const ORDER_ARROW: &str = "export const settleOrder = (order) => {\n  let subtotal = 0;\n  for (const item of order.lines) {\n    if (item.refunded) {\n      continue;\n    }\n    subtotal += item.amount;\n  }\n  order.total = subtotal;\n  return subtotal;\n};\n";

    fn parsed(text: &str) -> ParsedFile {
        ParsedFile::parse("a.ts".to_string(), Language::TypeScript, text.to_string(), false).expect("parse")
    }

    fn decode(text: &str) -> Vec<StructuralBody> {
        extract_script_structural_blocks(&parsed(text))
            .into_iter()
            .filter_map(|(line, payload)| decode_record("a.ts", line, &payload))
            .collect()
    }

    #[test]
    fn renamed_bindings_share_logic_and_match_the_witness() {
        let invoice = decode(INVOICE_FN);
        let order = decode(ORDER_ARROW);
        assert_eq!(invoice.len(), 1);
        assert_eq!(order.len(), 1);
        assert_eq!(invoice[0].structural_hash, order[0].structural_hash);
        assert_ne!(invoice[0].exact_hash, order[0].exact_hash);
        assert_eq!(invoice[0].bindings, vec!["total", "line", "invoice"]);
        assert_eq!(order[0].bindings, vec!["subtotal", "item", "order"]);
        assert_eq!(invoice[0].name, "settleInvoice");
        assert_eq!(order[0].name, "settleOrder");
    }

    #[test]
    fn catch_clauses_and_shorthand_properties_are_alpha_normalized() {
        const READ_ONE: &str = "export async function readOne(filePath: string): Promise<string | null> {\n  try {\n    const trimmed = (await readFile(filePath, \"utf-8\")).trim();\n    const payload = { trimmed };\n    return payload.trimmed.length > 0 ? payload.trimmed : null;\n  } catch (error) {\n    if (isMissing(error)) {\n      return null;\n    }\n    throw error;\n  }\n}\n";
        const READ_TWO: &str = "export async function readTwo(targetPath: string): Promise<string | null> {\n  try {\n    const cleaned = (await readFile(targetPath, \"utf-8\")).trim();\n    const result = { trimmed: cleaned };\n    return result.trimmed.length > 0 ? result.trimmed : null;\n  } catch (err) {\n    if (isMissing(err)) {\n      return null;\n    }\n    throw err;\n  }\n}\n";
        let one = decode(READ_ONE);
        let two = decode(READ_TWO);
        assert_eq!(one.len(), 1);
        assert_eq!(two.len(), 1);
        assert_eq!(one[0].structural_hash, two[0].structural_hash);
        let witness =
            crate::checks::core::clones_and_types::structural::format_witness(&one[0].bindings, &two[0].bindings);
        assert!(witness.contains("error->err"), "{witness}");
        assert!(witness.contains("filePath->targetPath"), "{witness}");
    }

    #[test]
    fn precision_invariants_stay_distinct() {
        let exact = (
            INVOICE_FN.to_string(),
            INVOICE_FN.replace("settleInvoice", "settleAgain"),
        );
        let exact_left = decode(&exact.0);
        let exact_right = decode(&exact.1);
        assert_eq!(exact_left[0].structural_hash, exact_right[0].structural_hash);
        assert_eq!(exact_left[0].exact_hash, exact_right[0].exact_hash);
        let pairs = [
            (
                "export function sub(a: number, b: number) { if (a < 0) { return 0; } const d = a - b; log(d); save(d); return d; }\n".to_string(),
                "export function rsub(a: number, b: number) { if (b < 0) { return 0; } const d = b - a; log(d); save(d); return d; }\n".to_string(),
            ),
            (
                "export function a(payload: any) { const { userId } = payload; if (!userId) { return null; } log(userId); save(userId); return { userId }; }\n".to_string(),
                "export function b(input: any) { const { orderId } = input; if (!orderId) { return null; } log(orderId); save(orderId); return { orderId }; }\n".to_string(),
            ),
            (
                "export function a({ userId }: any) { if (!userId) { return null; } const id = clean(userId); log(id); save(id); return id; }\n".to_string(),
                "export function b({ orderId }: any) { if (!orderId) { return null; } const id = clean(orderId); log(id); save(id); return id; }\n".to_string(),
            ),
            (
                "export function a(raw: string) { if (!raw) { return null; } const data = parse(raw) as User; log(data); save(data); return data; }\n".to_string(),
                "export function b(text: string) { if (!text) { return null; } const item = parse(text) as Order; log(item); save(item); return item; }\n".to_string(),
            ),
            (
                "export function ViewA(a: string) { if (!a) { return null; } const label = clean(a); log(label); save(label); return <a>{label}</a>; }\n".to_string(),
                "export function ViewB(b: string) { if (!b) { return null; } const label = clean(b); log(label); save(label); return <b>{label}</b>; }\n".to_string(),
            ),
            (
                INVOICE_FN.replace("export function", "export async function"),
                ORDER_ARROW.to_string(),
            ),
        ];
        for (first_text, second_text) in pairs {
            let first = if first_text.contains('<') {
                ParsedFile::parse("a.tsx".to_string(), Language::Tsx, first_text.clone(), false).expect("parse")
            } else {
                parsed(&first_text)
            };
            let second = if second_text.contains('<') {
                ParsedFile::parse("b.tsx".to_string(), Language::Tsx, second_text.clone(), false).expect("parse")
            } else {
                parsed(&second_text)
            };
            let left = extract_script_structural_blocks(&first);
            let right = extract_script_structural_blocks(&second);
            let left_hash = left
                .first()
                .map(|(_, payload)| payload.split('\u{1f}').next().unwrap_or(""));
            let right_hash = right
                .first()
                .map(|(_, payload)| payload.split('\u{1f}').next().unwrap_or(""));
            assert_ne!(left_hash, right_hash, "{first_text} vs {second_text}");
        }
    }
}
