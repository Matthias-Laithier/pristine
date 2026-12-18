use crate::syntax::calls::callee_of;
use crate::syntax::python_scopes::own_nodes;
use crate::syntax::{FUNCTION_KINDS, ParsedFile, named_children};
use std::path::Path;
use tree_sitter::Node;
mod resolution;
pub use resolution::ScriptResolution;
pub const LEXICAL_SCOPES: &[&str] = &["statement_block", "catch_clause", "for_statement", "for_in_statement"];
pub const TEST_NAMES: &[&str] = &["test", "it"];
pub(super) const FRAMEWORKS: &[&str] = &["vitest", "@jest/globals"];
pub(super) const GLOBALS: &[&str] = &[
    "test",
    "it",
    "expect",
    "vi",
    "jest",
    "describe",
    "beforeEach",
    "beforeAll",
    "Math",
    "setTimeout",
    "Date",
    "fit",
    "fdescribe",
    "xit",
    "xtest",
    "xdescribe",
];
pub(super) const MODIFIERS: &[&str] = &["only", "skip", "todo", "concurrent", "sequential", "each", "for"];
pub(super) const SCOPES: &[&str] = &[
    "function_definition",
    "function_declaration",
    "generator_function_declaration",
    "method_definition",
    "lambda",
    "arrow_function",
    "function_expression",
    "statement_block",
    "catch_clause",
    "for_statement",
    "for_in_statement",
    "program",
];
pub fn has_script_test_suffix(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    let Some((stem, extension)) = name.rsplit_once('.') else {
        return false;
    };
    (stem.ends_with(".test") || stem.ends_with(".spec"))
        && matches!(extension, "ts" | "tsx" | "js" | "jsx" | "mts" | "cts" | "mjs" | "cjs")
}
pub fn callback(call: Node<'_>) -> Option<Node<'_>> {
    let arguments = call.child_by_field_name("arguments")?;
    named_children(arguments)
        .into_iter()
        .rev()
        .find(|child| FUNCTION_KINDS.contains(&child.kind()))
}
fn framework_target<'a>(parsed: &ParsedFile, call: Node<'a>) -> Node<'a> {
    let function = call
        .child_by_field_name("function")
        .filter(|function| function.kind() == "call_expression")
        .filter(|function| function.child_by_field_name("function").is_some());
    match function {
        Some(function)
            if matches!(
                callee_of(&parsed.text, function).rsplit('.').next(),
                Some("each" | "for")
            ) =>
        {
            function
        }
        _ => call,
    }
}
fn callee_members_match(callee: &str, names: &[&str]) -> bool {
    let Some((_, tail)) = callee.split_once('.') else {
        return true;
    };
    let mut members = tail.split('.');
    let head = members.next().unwrap_or("");
    (names.contains(&head) || MODIFIERS.contains(&head)) && members.all(|member| MODIFIERS.contains(&member))
}
pub fn framework_call(parsed: &ParsedFile, resolution: &mut ScriptResolution, call: Node<'_>, names: &[&str]) -> bool {
    let target = framework_target(parsed, call);
    callee_members_match(callee_of(&parsed.text, target).as_ref(), names)
        && resolution.framework_head(parsed, target, names)
}
pub struct ScriptTests<'a> {
    pub resolution: ScriptResolution,
    pub callbacks: Vec<Node<'a>>,
}
fn test_callbacks<'a>(parsed: &'a ParsedFile, resolution: &mut ScriptResolution) -> Vec<Node<'a>> {
    parsed
        .nodes_of(&["call_expression"])
        .into_iter()
        .filter_map(|call| callback(call).filter(|_| framework_call(parsed, resolution, call, TEST_NAMES)))
        .collect()
}
pub fn script_tests<'a>(parsed: &'a ParsedFile) -> ScriptTests<'a> {
    let mut resolution = ScriptResolution::default();
    let callbacks = match parsed.language.is_script() && has_script_test_suffix(parsed.pure_path()) {
        true => test_callbacks(parsed, &mut resolution),
        false => Vec::new(),
    };
    ScriptTests { resolution, callbacks }
}
pub fn owned_calls<'a>(scope: Node<'a>) -> Vec<Node<'a>> {
    own_nodes(scope, FUNCTION_KINDS, Some(&["call_expression"]))
}
pub fn nodes_in_spans<'a>(nodes: &[Node<'a>], containers: &[Node<'a>]) -> Vec<Node<'a>> {
    if nodes.is_empty() || containers.is_empty() {
        return Vec::new();
    }
    let spans = merged_spans(containers);
    nodes
        .iter()
        .copied()
        .filter(|node| {
            let index = spans.partition_point(|(start, _)| *start <= node.start_byte());
            index > 0 && node.end_byte() <= spans[index - 1].1
        })
        .collect()
}
fn merged_spans(containers: &[Node<'_>]) -> Vec<(usize, usize)> {
    let mut spans: Vec<(usize, usize)> = containers
        .iter()
        .map(|node| (node.start_byte(), node.end_byte()))
        .collect();
    spans.sort_unstable();
    let (mut merged, mut read) = (0, 0);
    while read < spans.len() {
        let (start, end) = spans[read];
        if merged > 0 && start <= spans[merged - 1].1 {
            spans[merged - 1].1 = spans[merged - 1].1.max(end);
        } else {
            spans[merged] = (start, end);
            merged += 1;
        }
        read += 1;
    }
    spans.truncate(merged);
    spans
}
