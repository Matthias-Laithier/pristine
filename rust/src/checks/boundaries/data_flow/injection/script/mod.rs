mod imports;
mod injections;
mod trust;

use std::sync::LazyLock;

use regex::Regex;
use rustc_hash::FxHashMap;
use tree_sitter::Node;

use super::CHECK_ID;
use super::has_identifier;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::{ParsedFile, line_of, named_children};
use imports::child_process_bindings;
use injections::{RAW_UNSAFE_METHODS, eval_or_raw_message, process_message};
use trust::all_trusted;

pub(super) const DEFAULT: &str = "default";
pub(super) const NAMESPACE: &str = "*";
pub(super) const EVAL_FIX: &str = "parse the value into data, such as with JSON.parse";
const SQL_QUERY_METHODS: &[&str] = &["query", "execute", "raw"];
const SQL_FIX: &str =
    "use parameterized placeholders ($1 / ?) instead of interpolating values into a SQL template literal";

static SQL_TEMPLATE_RE: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:SELECT|INSERT\s+INTO|UPDATE\s+\w+\s+SET|DELETE\s+FROM|DROP\s+TABLE|ALTER\s+TABLE)\b").ok()
});

type Messages = Vec<(usize, String)>;

fn has_template_substitution(node: Node<'_>) -> bool {
    let mut cursor = node.walk();
    node.named_children(&mut cursor)
        .any(|child| child.kind() == "template_substitution")
}

fn sql_template_message<'tree>(parsed: &ParsedFile, template: Node<'tree>) -> Option<(Node<'tree>, String)> {
    if !has_template_substitution(template) {
        return None;
    }
    let arguments = template.parent().filter(|parent| parent.kind() == "arguments")?;
    arguments.named_child(0).filter(|first| *first == template)?;
    let call = arguments.parent().filter(|parent| parent.kind() == "call_expression")?;
    call.child_by_field_name("arguments")
        .filter(|owner| *owner == arguments)?;
    let function = call
        .child_by_field_name("function")
        .filter(|f| f.kind() == "member_expression")?;
    let method = parsed.text_of(function.child_by_field_name("property")).unwrap_or("");
    let literal = SQL_TEMPLATE_RE
        .as_ref()
        .is_some_and(|regex| regex.is_match(parsed.node_text(template)));
    if !SQL_QUERY_METHODS.contains(&method) || !literal {
        return None;
    }
    Some((
        call,
        format!("'{method}()' runs SQL built with template literal interpolation; {SQL_FIX}"),
    ))
}

fn new_function_message(parsed: &ParsedFile, node: Node<'_>) -> Option<String> {
    let constructor = node.child_by_field_name("constructor")?;
    if parsed.text_of(Some(constructor)) != Some("Function") {
        return None;
    }
    let args = node.child_by_field_name("arguments")?;
    (!all_trusted(parsed, &named_children(args)))
        .then(|| format!("'Function' evaluates a non-literal value as code; {EVAL_FIX}"))
}

fn process_messages(
    parsed: &ParsedFile,
    bindings: &FxHashMap<String, String>,
    calls: &[Node<'_>],
    is_ascii: bool,
) -> Messages {
    if bindings.is_empty() {
        return Vec::new();
    }
    let mut first_chars: Vec<u8> = bindings
        .keys()
        .filter_map(|name| name.as_bytes().first().copied())
        .collect();
    first_chars.sort_unstable();
    let mut messages = Vec::new();
    for node in calls.iter().copied() {
        if let Some(message) = process_message(parsed, node, bindings, &first_chars, is_ascii) {
            messages.push((line_of(node), message));
        }
    }
    messages
}

fn eval_messages(parsed: &ParsedFile, calls: &[Node<'_>], has_raw: bool, has_eval: bool, is_ascii: bool) -> Messages {
    if !has_raw && !has_eval {
        return Vec::new();
    }
    let mut evals = Vec::new();
    for node in calls.iter().copied() {
        if let Some(message) = eval_or_raw_message(parsed, node, has_raw, has_eval, is_ascii) {
            evals.push((line_of(node), message));
        }
    }
    evals
}

fn template_messages(parsed: &ParsedFile, has_calls: bool) -> Messages {
    let text = &parsed.text;
    let templated =
        text.contains("${") && (text.contains(".query(") || text.contains(".execute(") || text.contains(".raw("));
    if !has_calls || !templated {
        return Vec::new();
    }
    let mut matched: Vec<_> = parsed
        .nodes_of(&["template_string"])
        .into_iter()
        .filter_map(|template| sql_template_message(parsed, template))
        .collect();
    matched.sort_by_key(|(call, _)| (call.start_byte(), std::cmp::Reverse(call.end_byte())));
    matched
        .into_iter()
        .map(|(call, message)| (line_of(call), message))
        .collect()
}

fn function_messages(parsed: &ParsedFile) -> Messages {
    if !parsed.has_kind("new_expression") || !has_identifier(&parsed.text, "Function") {
        return Vec::new();
    }
    let nodes = parsed.nodes_of(&["new_expression"]);
    nodes
        .into_iter()
        .filter_map(|node| new_function_message(parsed, node).map(|m| (line_of(node), m)))
        .collect()
}

fn expressions(parsed: &ParsedFile) -> (Messages, Messages, Messages, Messages) {
    let text = &parsed.text;
    let has_calls = parsed.has_kind("call_expression");
    let scan_processes = has_calls
        && text.contains("child_process")
        && (has_identifier(text, "exec") || has_identifier(text, "execSync"));
    let bindings = if scan_processes {
        child_process_bindings(parsed)
    } else {
        FxHashMap::default()
    };
    let has_raw = has_calls && RAW_UNSAFE_METHODS.iter().any(|method| text.contains(method));
    let has_eval = has_calls && has_identifier(text, "eval");
    let calls = if !bindings.is_empty() || has_raw || has_eval {
        parsed.nodes_of(&["call_expression"])
    } else {
        Vec::new()
    };
    let is_ascii = calls.is_empty() || parsed.is_ascii();
    (
        process_messages(parsed, &bindings, &calls, is_ascii),
        eval_messages(parsed, &calls, has_raw, has_eval, is_ascii),
        template_messages(parsed, has_calls),
        function_messages(parsed),
    )
}

pub fn scan_script(parsed: &ParsedFile) -> Vec<Finding> {
    let (processes, evals, templates, functions) = expressions(parsed);
    let mut found = injections::scan_markup(parsed);
    found.extend(evals);
    found.extend(templates);
    found.extend(functions);
    if found.len() > 1 {
        found.sort_by_key(|(line, _)| *line);
    }
    processes
        .into_iter()
        .chain(found)
        .map(|(line, message)| Finding::code(parsed.path.clone(), line, CHECK_ID, Severity::Error, message))
        .collect()
}
