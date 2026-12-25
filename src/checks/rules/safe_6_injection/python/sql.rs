use std::sync::LazyLock;

use regex::Regex;
use tree_sitter::Node;

use super::super::has_identifier;
use super::trust::is_trusted;
use super::{Bindings, assigned_values};
use crate::syntax::python_calls::{import_bindings, keyword_values, positional_arguments};
use crate::syntax::python_scopes::enclosing_scope;
use crate::syntax::python_strings::{STRING_KINDS, built_string};
use crate::syntax::{ParsedFile, line_of, named_children};

const SQL_FUNCTIONS: &[&str] = &[
    "execute",
    "executemany",
    "executescript",
    "fetch",
    "fetchrow",
    "fetchval",
    "fetch_all",
    "fetch_one",
    "text",
    "raw",
];
const SQL_KWARGS: &[&str] = &["sql", "statement", "query"];
const SQL_FIX: &str = "pass values as bound parameters, and map identifiers through a fixed literal mapping";

static SQL_START: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r"(?i)\A\s*(?:--[^\n]*\n\s*)*(SELECT|INSERT|UPDATE|DELETE|WITH|CREATE|DROP|ALTER)\b").ok()
});

fn is_built_sql(parsed: &ParsedFile, node: Node<'_>, bindings: &Bindings) -> bool {
    let Some(built) = built_string(&parsed.text, node) else {
        return false;
    };
    let template = built.template;
    let head = if template.kind() == "concatenated_string" && template.named_child_count() > 0 {
        template.named_child(0).unwrap_or(template)
    } else {
        template
    };
    let parts = if head.kind() == "string" {
        named_children(head)
    } else {
        Vec::new()
    };
    let lead = parts
        .get(1)
        .filter(|part| part.kind() == "string_content")
        .and_then(|part| parsed.text_of(Some(*part)))
        .unwrap_or("");
    if !STRING_KINDS.contains(&template.kind()) || !SQL_START.as_ref().is_some_and(|regex| regex.is_match(lead)) {
        return false;
    }
    !built
        .values
        .into_iter()
        .all(|value| is_trusted(parsed, Some(value), bindings, "sql"))
}

fn sql_target_arg<'tree>(parsed: &ParsedFile, args_node: Option<Node<'tree>>) -> Option<Node<'tree>> {
    let args = named_children(args_node?);
    if let Some(first) = positional_arguments(&args).first() {
        return Some(*first);
    }
    let keywords = keyword_values(&parsed.text, &args);
    SQL_KWARGS.iter().find_map(|name| keywords.get(*name).copied())
}

fn is_dynamic_sql_arg(parsed: &ParsedFile, arg: Node<'_>, bindings: &Bindings) -> bool {
    if is_built_sql(parsed, arg, bindings) {
        return true;
    }
    if arg.kind() != "identifier" {
        return false;
    }
    let name = parsed.node_text(arg);
    if name.is_empty() {
        return false;
    }
    let values = assigned_values(parsed, enclosing_scope(arg), name, arg);
    values.into_iter().any(|value| is_built_sql(parsed, value, bindings))
}

pub(super) fn may_scan_sql(parsed: &ParsedFile) -> bool {
    let bytes = parsed.bytes();
    let has_quote = memchr::memchr(b'"', bytes).is_some() || memchr::memchr(b'\'', bytes).is_some();
    has_quote
        && SQL_FUNCTIONS
            .iter()
            .any(|function| has_identifier(&parsed.text, function))
        && (parsed.text.contains(".format")
            || memchr::memchr(b'{', bytes).is_some()
            || memchr::memchr(b'+', bytes).is_some()
            || memchr::memchr(b'%', bytes).is_some())
}

fn sql_callee(parsed: &ParsedFile, node: Node<'_>, is_ascii: bool) -> Option<String> {
    let function = node.named_child(0)?;
    let slice = parsed
        .text
        .get(function.start_byte()..function.end_byte())
        .unwrap_or("");
    if is_ascii && !SQL_FUNCTIONS.iter().any(|suffix| slice.ends_with(suffix)) {
        return None;
    }
    let tail = if function.kind() == "attribute" {
        function.child_by_field_name("attribute").unwrap_or(function)
    } else {
        function
    };
    parsed.text_of(Some(tail)).filter(|tail| SQL_FUNCTIONS.contains(tail))?;
    Some(
        parsed
            .text_of(Some(function))
            .unwrap_or("")
            .split_whitespace()
            .collect(),
    )
}

fn dynamic_target(parsed: &ParsedFile, node: Node<'_>, bindings: &Bindings) -> bool {
    sql_target_arg(parsed, node.child_by_field_name("arguments"))
        .is_some_and(|arg| is_dynamic_sql_arg(parsed, arg, bindings))
}

pub(super) fn scan_sql(parsed: &ParsedFile, calls: &[Node<'_>], out: &mut Vec<(usize, String)>) {
    let has_builder =
        parsed.text.contains(".format") || parsed.has_kind("interpolation") || parsed.has_kind("binary_operator");
    if !parsed.has_kind("string") || !has_builder {
        return;
    }
    let bindings = import_bindings(parsed);
    let is_ascii = parsed.is_ascii();
    for node in calls.iter().copied() {
        let Some(callee) = sql_callee(parsed, node, is_ascii) else {
            continue;
        };
        if !SQL_FUNCTIONS.contains(&callee.rsplit('.').next().unwrap_or("")) {
            continue;
        }
        if dynamic_target(parsed, node, &bindings) {
            out.push((
                line_of(node),
                format!("'{callee}' receives SQL built from non-literal values; {SQL_FIX}"),
            ));
        }
    }
}
