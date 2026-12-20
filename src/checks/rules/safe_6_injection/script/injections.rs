use std::sync::LazyLock;

use aho_corasick::AhoCorasick;
use rustc_hash::FxHashMap;
use tree_sitter::Node;

use super::trust::{all_trusted, is_built, is_trusted};
use super::{EVAL_FIX, NAMESPACE, has_identifier};
use crate::syntax::{ParsedFile, line_of, named_children};

const EVAL_LENGTH: usize = 4;
const MARKUP_PROPERTIES: &[&str] = &["innerHTML", "outerHTML"];
const ASSIGNMENT_KINDS: &[&str] = &["assignment_expression", "augmented_assignment_expression"];
const DANGEROUS_ATTRIBUTE: &str = "dangerouslySetInnerHTML";
const RAW_UNSAFE_METHODS: &[&str] = &["$queryRawUnsafe", "$executeRawUnsafe"];
const SHELL_EXECUTORS: &[&str] = &["exec", "execSync"];
const MARKUP_FIX: &str =
    "render text through the framework or textContent, or sanitize the markup at one owning boundary";
const RAW_FIX: &str = "use the tagged $queryRaw or $executeRaw template, which binds every value";
const SHELL_FIX: &str = "pass an argument list to execFile or spawn without a shell";

static SCRIPT_SINK_AC: LazyLock<Option<AhoCorasick>> = LazyLock::new(|| {
    AhoCorasick::new([
        "child_process",
        "eval",
        "RawUnsafe",
        ".query(",
        ".execute(",
        ".raw(",
        "Function",
        "InnerHTML",
        "innerHTML",
        "outerHTML",
    ])
    .ok()
});

pub(super) fn may_have_script_sink(bytes: &[u8]) -> bool {
    SCRIPT_SINK_AC.as_ref().is_none_or(|ac| ac.is_match(bytes))
}

pub(super) fn first_arg(node: Node<'_>) -> Option<Node<'_>> {
    node.child_by_field_name("arguments")
        .filter(|args| args.named_child_count() > 0)
        .and_then(|args| args.named_child(0))
}

pub(super) fn process_message(
    parsed: &ParsedFile,
    node: Node<'_>,
    bindings: &FxHashMap<String, String>,
    first_chars: &[u8],
    is_ascii: bool,
) -> Option<String> {
    let text = &parsed.text;
    if is_ascii && !first_chars.contains(&text.as_bytes()[node.start_byte()]) {
        return None;
    }
    let function = node.named_child(0)?;
    let raw = parsed.text_of(Some(function)).unwrap_or("");
    let callee = raw.split_whitespace().collect::<String>();
    let (receiver, member) = callee.rsplit_once('.').unwrap_or(("", callee.as_str()));
    let is_shell = if receiver.is_empty() {
        bindings
            .get(&callee)
            .is_some_and(|target| SHELL_EXECUTORS.contains(&target.as_str()))
    } else {
        bindings.get(receiver).map(String::as_str) == Some(NAMESPACE) && SHELL_EXECUTORS.contains(&member)
    };
    (is_shell && first_arg(node).is_some_and(|first| is_built(parsed, first)))
        .then(|| format!("'{callee}' runs a shell command built from non-literal values; {SHELL_FIX}"))
}

fn html_values<'tree>(parsed: &ParsedFile, attribute: Node<'tree>) -> Vec<Node<'tree>> {
    let expressions = named_children(attribute)
        .into_iter()
        .filter(|node| node.kind() == "jsx_expression");
    let objects = expressions
        .flat_map(named_children)
        .filter(|node| node.kind() == "object");
    objects
        .flat_map(named_children)
        .filter(|pair| pair.kind() == "pair" && parsed.text_of(pair.child_by_field_name("key")) == Some("__html"))
        .map(|pair| pair.child_by_field_name("value").unwrap_or(pair))
        .collect()
}

fn scan_jsx_markup(parsed: &ParsedFile, out: &mut Vec<(usize, String)>) {
    for node in parsed.nodes_of(&["jsx_attribute"]) {
        if node.named_child_count() == 0 || parsed.text_of(node.named_child(0)) != Some(DANGEROUS_ATTRIBUTE) {
            continue;
        }
        if !all_trusted(parsed, &html_values(parsed, node)) {
            out.push((
                line_of(node),
                format!("'{DANGEROUS_ATTRIBUTE}' renders non-literal markup; {MARKUP_FIX}"),
            ));
        }
    }
}

fn assignment_markup_message(parsed: &ParsedFile, node: Node<'_>) -> Option<String> {
    let left = node
        .child_by_field_name("left")
        .filter(|left| left.kind() == "member_expression")?;
    let property = parsed.text_of(left.child_by_field_name("property")).unwrap_or("");
    if !MARKUP_PROPERTIES.contains(&property) {
        return None;
    }
    let right = node.child_by_field_name("right")?;
    (!is_trusted(parsed, right)).then(|| format!("'{property}' receives non-literal markup; {MARKUP_FIX}"))
}

fn scan_kind_markup(parsed: &ParsedFile, kind: &str, out: &mut Vec<(usize, String)>) {
    for node in parsed.nodes_of(&[kind]) {
        if let Some(message) = assignment_markup_message(parsed, node) {
            out.push((line_of(node), message));
        }
    }
}

fn scan_assignment_markup(parsed: &ParsedFile, out: &mut Vec<(usize, String)>) {
    for kind in ASSIGNMENT_KINDS {
        scan_kind_markup(parsed, kind, out);
    }
}

fn eval_message(parsed: &ParsedFile, node: Node<'_>, function: Node<'_>) -> Option<String> {
    let args = parsed
        .text_of(Some(function))
        .filter(|text| *text == "eval")
        .and_then(|_| node.child_by_field_name("arguments"));
    let trusted = args.is_none_or(|args| all_trusted(parsed, &named_children(args)));
    (!trusted).then(|| format!("'eval' evaluates a non-literal value as code; {EVAL_FIX}"))
}

#[derive(Clone, Copy)]
pub(super) struct EvalScanOptions {
    pub(super) raw_sql: bool,
    pub(super) eval: bool,
    pub(super) is_ascii: bool,
}

impl EvalScanOptions {
    pub(super) fn detect(text: &str, has_calls: bool) -> Self {
        Self {
            raw_sql: has_calls && RAW_UNSAFE_METHODS.iter().any(|method| text.contains(method)),
            eval: has_calls && has_identifier(text, "eval"),
            is_ascii: true,
        }
    }

    pub(super) fn is_enabled(self) -> bool {
        self.raw_sql || self.eval
    }
}

fn raw_message(parsed: &ParsedFile, node: Node<'_>, function: Node<'_>, options: EvalScanOptions) -> Option<String> {
    if !options.raw_sql || function.kind() != "member_expression" {
        return None;
    }
    let slice = parsed
        .text
        .get(function.start_byte()..function.end_byte())
        .unwrap_or("");
    if options.is_ascii && !slice.ends_with("RawUnsafe") {
        return None;
    }
    let method = parsed.text_of(function.child_by_field_name("property")).unwrap_or("");
    (RAW_UNSAFE_METHODS.contains(&method) && first_arg(node).is_some_and(|first| !is_trusted(parsed, first)))
        .then(|| format!("'{method}' runs SQL built from non-literal values; {RAW_FIX}"))
}

pub(super) fn eval_or_raw_message(parsed: &ParsedFile, node: Node<'_>, options: EvalScanOptions) -> Option<String> {
    let function = node.named_child(0)?;
    let sized = !options.is_ascii || function.end_byte() - function.start_byte() == EVAL_LENGTH;
    if options.eval && function.kind() == "identifier" && sized {
        return eval_message(parsed, node, function);
    }
    raw_message(parsed, node, function, options)
}

pub(super) fn scan_markup(parsed: &ParsedFile) -> Vec<(usize, String)> {
    let text = &parsed.text;
    let mut found = Vec::new();
    if text.contains("InnerHTML") && parsed.has_kind("jsx_attribute") {
        scan_jsx_markup(parsed, &mut found);
    }
    if (text.contains("innerHTML") || text.contains("outerHTML"))
        && (parsed.has_kind("assignment_expression") || parsed.has_kind("augmented_assignment_expression"))
    {
        scan_assignment_markup(parsed, &mut found);
    }
    found
}
