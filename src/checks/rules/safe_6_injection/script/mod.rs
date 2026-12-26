mod escaping;
mod imports;
mod injections;
mod trust;

use std::sync::LazyLock;

use regex::Regex;
use rustc_hash::FxHashMap;
use tree_sitter::Node;

use super::CHECK_ID;
use super::has_identifier;
use crate::checks::definitions::FileVisitor;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::{ParsedFile, line_of, named_children};
use imports::child_process_bindings;
use injections::{EvalScanOptions, eval_or_raw_message, may_have_script_sink, process_message};
use trust::all_trusted;

pub(super) const SCRIPT_KINDS: &[&str] = &["program"];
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

struct ScriptInjectionVisitor;

impl<'a> FileVisitor<'a> for ScriptInjectionVisitor {
    fn visit(&mut self, _parsed: &'a ParsedFile, _node: Node<'a>) {}

    fn finish(self: Box<Self>, parsed: &'a ParsedFile, out: &mut Vec<Finding>) {
        out.extend(scan_script(parsed));
    }
}

pub(super) fn start_script<'a>(parsed: &'a ParsedFile) -> Option<Box<dyn FileVisitor<'a> + 'a>> {
    may_have_script_sink(parsed.bytes()).then(|| Box::new(ScriptInjectionVisitor) as Box<dyn FileVisitor<'a> + 'a>)
}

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

fn eval_messages(parsed: &ParsedFile, calls: &[Node<'_>], options: EvalScanOptions) -> Messages {
    if !options.is_enabled() {
        return Vec::new();
    }
    let mut evals = Vec::new();
    for node in calls.iter().copied() {
        if let Some(message) = eval_or_raw_message(parsed, node, options) {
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
    if !has_identifier(&parsed.text, "Function") || !parsed.has_kind("new_expression") {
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
    let may_process =
        text.contains("child_process") && (has_identifier(text, "exec") || has_identifier(text, "execSync"));
    let mut eval_options = EvalScanOptions::detect(text, true);
    let may_template =
        text.contains("${") && (text.contains(".query(") || text.contains(".execute(") || text.contains(".raw("));
    let has_calls = (may_process || eval_options.is_enabled() || may_template) && parsed.has_kind("call_expression");
    let bindings = if has_calls && may_process {
        child_process_bindings(parsed)
    } else {
        FxHashMap::default()
    };
    let calls = if has_calls && (!bindings.is_empty() || eval_options.is_enabled()) {
        parsed.nodes_of(&["call_expression"])
    } else {
        Vec::new()
    };
    let is_ascii = calls.is_empty() || parsed.is_ascii();
    eval_options.is_ascii = is_ascii;
    (
        process_messages(parsed, &bindings, &calls, is_ascii),
        eval_messages(parsed, &calls, eval_options),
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
