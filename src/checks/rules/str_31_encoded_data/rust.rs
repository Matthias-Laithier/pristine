use tree_sitter::Node;

use crate::checks::definitions::FileVisitor;
use crate::files::is_non_production_rust_or_test_support_target;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::{ParsedFile, is_in_rust_test_scope, named_children};

use super::MIN_RECORDS;
use super::rust_bindings::{call_arguments, is_comment};
use super::rust_literals::decode_rust_literal;
use super::rust_records::{SPLIT_SEPARATORS, packed_split_records, repeated_positional_rows};
use super::rust_values::resolve_static_string;
use super::values::structured_json;
use crate::checks::core::readability_python::contract::finding;

const JSON_MSG: &str = "use a typed constructor or collection literal instead of decoding source-defined JSON";
const SPLIT_MSG: &str = "replace the delimiter-packed string with a structured collection";
const POSITIONAL_MSG: &str = "replace repeated delimiter-encoded positional strings with a typed struct or enum";

fn imports_serde_json_fn(parsed: &ParsedFile, fn_name: &str) -> bool {
    parsed.nodes_of(&["use_declaration"]).into_iter().any(|use_node| {
        let text = parsed.node_text(use_node);
        text.contains("serde_json") && text.contains(fn_name)
    })
}

fn is_serde_json_decode_callee(parsed: &ParsedFile, callee: Node<'_>) -> bool {
    let target = if callee.kind() == "generic_function" {
        callee.child_by_field_name("function").unwrap_or(callee)
    } else {
        callee
    };
    let text = parsed.node_text(target);
    if text.ends_with("serde_json::from_str") || text.ends_with("serde_json::from_slice") {
        return true;
    }
    matches!(text, "from_str" | "from_slice") && imports_serde_json_fn(parsed, text)
}

fn call_finding(parsed: &ParsedFile, call: Node<'_>, has_json: bool, has_split: bool) -> Option<Finding> {
    let function = call.child_by_field_name("function")?;
    if has_json && is_serde_json_decode_callee(parsed, function) {
        if is_in_rust_test_scope(parsed, call) {
            return None;
        }
        let args = call_arguments(call);
        let value = resolve_static_string(parsed, args.first().copied(), 0);
        return structured_json(value).then(|| finding(parsed, call, "STR-31", Severity::Error, JSON_MSG));
    }
    if !has_split || function.kind() != "field_expression" {
        return None;
    }
    let method = parsed.node_text(function.child_by_field_name("field")?);
    if (method != "split" && method != "lines") || is_in_rust_test_scope(parsed, call) {
        return None;
    }
    split_or_lines_finding(parsed, call, function, method)
}

fn split_or_lines_finding(parsed: &ParsedFile, call: Node<'_>, function: Node<'_>, method: &str) -> Option<Finding> {
    let args = call_arguments(call);
    if method == "lines" && !args.is_empty() {
        return None;
    }
    let receiver = resolve_static_string(parsed, function.child_by_field_name("value"), 0)?;
    if method == "split" {
        let sep = resolve_static_string(parsed, args.first().copied(), 0)?;
        return (SPLIT_SEPARATORS.contains(&sep.as_str()) && packed_split_records(&receiver, &sep))
            .then(|| finding(parsed, call, "STR-31", Severity::Error, SPLIT_MSG));
    }
    let rows: Vec<&str> = receiver.lines().map(str::trim).filter(|row| !row.is_empty()).collect();
    repeated_positional_rows(&rows).then(|| finding(parsed, call, "STR-31", Severity::Error, SPLIT_MSG))
}

fn is_rust_string_kind(kind: &str) -> bool {
    matches!(kind, "string_literal" | "raw_string_literal" | "char_literal")
}

fn collect_string_rows(parsed: &ParsedFile, container: Node<'_>, skip_attrs: bool) -> Option<Vec<String>> {
    if container.named_child_count() < MIN_RECORDS {
        return None;
    }
    let mut cursor = container.walk();
    let mut rows = Vec::new();
    for child in container.named_children(&mut cursor) {
        let kind = child.kind();
        if is_comment(kind) || (skip_attrs && kind == "attribute_item") {
            continue;
        }
        if !is_rust_string_kind(kind) {
            return None;
        }
        rows.push(decode_rust_literal(kind, parsed.node_text(child))?);
    }
    (rows.len() >= MIN_RECORDS).then_some(rows)
}

fn vec_macro_string_rows(parsed: &ParsedFile, call: Node<'_>) -> Option<Vec<String>> {
    let name = parsed.node_text(call.child_by_field_name("macro")?);
    if name != "vec" && !name.ends_with("::vec") {
        return None;
    }
    let tree = named_children(call)
        .into_iter()
        .find(|child| child.kind() == "token_tree")?;
    collect_string_rows(parsed, tree, false)
}

fn positional_collection_finding(parsed: &ParsedFile, node: Node<'_>, rows: Option<Vec<String>>) -> Option<Finding> {
    let rows = rows?;
    if is_in_rust_test_scope(parsed, node) {
        return None;
    }
    let refs: Vec<&str> = rows.iter().map(String::as_str).collect();
    repeated_positional_rows(&refs).then(|| finding(parsed, node, "STR-31", Severity::Error, POSITIONAL_MSG))
}

struct RustEncodedVisitor {
    has_json: bool,
    has_split: bool,
    has_array: bool,
    has_vec: bool,
    findings: Vec<Finding>,
}

impl<'a> FileVisitor<'a> for RustEncodedVisitor {
    fn visit(&mut self, parsed: &'a ParsedFile, node: Node<'a>) {
        let hit = match node.kind() {
            "call_expression" if self.has_json || self.has_split => {
                call_finding(parsed, node, self.has_json, self.has_split)
            }
            "array_expression" if self.has_array => {
                positional_collection_finding(parsed, node, collect_string_rows(parsed, node, true))
            }
            "macro_invocation" if self.has_vec => {
                positional_collection_finding(parsed, node, vec_macro_string_rows(parsed, node))
            }
            _ => None,
        };
        if let Some(found) = hit {
            self.findings.push(found);
        }
    }

    fn finish(mut self: Box<Self>, _parsed: &'a ParsedFile, out: &mut Vec<Finding>) {
        self.findings.sort_by_key(|item| item.line);
        out.extend(self.findings);
    }
}

pub(super) fn start_rust_visitor<'a>(parsed: &'a ParsedFile) -> Option<Box<dyn FileVisitor<'a> + 'a>> {
    if parsed.is_test || is_non_production_rust_or_test_support_target(parsed.pure_path()) || !parsed.text.contains('"')
    {
        return None;
    }
    let text = &parsed.text;
    let has_json = text.contains("serde_json") && (text.contains("from_str") || text.contains("from_slice"));
    let has_split = text.contains("split") || text.contains("lines");
    let has_array = text.contains('[');
    let has_vec = text.contains("vec");
    (has_json || has_split || has_array || has_vec).then(|| {
        Box::new(RustEncodedVisitor {
            has_json,
            has_split,
            has_array,
            has_vec,
            findings: Vec::new(),
        }) as _
    })
}
