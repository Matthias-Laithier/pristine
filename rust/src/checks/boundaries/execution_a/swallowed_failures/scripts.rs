use rustc_hash::{FxHashMap, FxHashSet};
use tree_sitter::Node;

use super::super::common::{self, body_text, call_function, compact_node, statements_of, text};
use super::verdicts::{is_default_return_candidate, logged_default, returned_values, script_default_constants};
use super::{CHECK_ID, HandlerScope, NARROW_HINT};
use crate::clients::script_calls::{DECLARATION_FIELDS, bound_names, declaration_names};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::{ParsedFile, line_of};

const SCRIPT_EMPTY_BODIES: &[&str] = &[
    "",
    "return",
    "return null",
    "return undefined",
    "return []",
    "return {}",
    "return \"\"",
    "return ''",
    "return ``",
];
const SCRIPT_LOGGED_EXTRAS: &[&str] = &["return false", "return 0"];

fn script_logged_defaults() -> FxHashSet<&'static str> {
    SCRIPT_EMPTY_BODIES
        .iter()
        .copied()
        .filter(|body| !body.is_empty() && *body != "return")
        .chain(SCRIPT_LOGGED_EXTRAS.iter().copied())
        .collect()
}

fn bound_names_for_kind(parsed: &ParsedFile, kind: &str, node: Node<'_>) -> FxHashSet<String> {
    if kind == "formal_parameters" {
        bound_names(parsed, Some(node))
    } else {
        declaration_names(parsed, node, true)
    }
}

fn script_bound_counts(parsed: &ParsedFile) -> FxHashMap<String, usize> {
    DECLARATION_FIELDS
        .iter()
        .map(|(kind, _)| *kind)
        .chain(["formal_parameters", "import_statement"])
        .flat_map(|kind| {
            parsed
                .nodes_of(&[kind])
                .into_iter()
                .flat_map(|node| bound_names_for_kind(parsed, kind, node))
        })
        .fold(FxHashMap::default(), |mut counts, name| {
            *counts.entry(name).or_default() += 1;
            counts
        })
}

fn script_scope(parsed: &ParsedFile, default_values: &FxHashSet<String>) -> HandlerScope {
    let names = script_bound_counts(parsed);
    let logging_callees = match names.get("console").copied().unwrap_or(0) {
        0 => parsed
            .nodes_of(&["call_expression"])
            .into_iter()
            .filter_map(|node| node.child_by_field_name("function"))
            .filter(|function| {
                function.kind() == "member_expression"
                    && text(parsed, function.child_by_field_name("object")) == "console"
            })
            .map(|function| compact_node(parsed, function))
            .collect(),
        _ => FxHashSet::default(),
    };
    HandlerScope {
        logging_callees,
        default_constants: script_default_constants(parsed, &names, default_values),
    }
}

fn logged_shape(
    parsed: &ParsedFile,
    statements: &[Node<'_>],
    scope: &mut Option<HandlerScope>,
    defaults: &FxHashSet<&'static str>,
    returned: &FxHashSet<String>,
) -> Option<String> {
    let candidate = is_default_return_candidate(parsed, *statements.last()?, defaults)?;
    let log_fns: Option<Vec<Node<'_>>> = statements[..statements.len() - 1]
        .iter()
        .map(|statement| {
            let function = call_function(*statement)?;
            (function.kind() == "member_expression"
                && text(parsed, function.child_by_field_name("object")) == "console")
                .then_some(function)
        })
        .collect();
    let log_fns = log_fns?;
    let scope = scope.get_or_insert_with(|| script_scope(parsed, returned));
    let result = logged_default(parsed, &log_fns, &candidate, defaults, scope)?;
    Some(format!("only logs, then does '{result}'"))
}

fn hidden_shape(
    parsed: &ParsedFile,
    body: Node<'_>,
    scope: &mut Option<HandlerScope>,
    defaults: &FxHashSet<&'static str>,
    returned: &FxHashSet<String>,
) -> Option<String> {
    let statements = statements_of(body);
    let body_text = body_text(parsed, &statements);
    match body_text.as_deref() {
        Some("") => Some("is empty".to_string()),
        Some(value) if SCRIPT_EMPTY_BODIES.contains(&value) => Some(format!("only does '{value}'")),
        Some(_) => None,
        None => logged_shape(parsed, &statements, scope, defaults, returned),
    }
}

pub fn script_swallows(parsed: &ParsedFile, clauses: &[Node<'_>]) -> Vec<Finding> {
    let defaults = script_logged_defaults();
    let returned = returned_values(&defaults);
    let mut scope = None;
    clauses
        .iter()
        .filter_map(|clause| {
            let body = clause.child_by_field_name("body").unwrap_or(*clause);
            let shape = hidden_shape(parsed, body, &mut scope, &defaults, &returned)?;
            Some(common::check_finding!(
                parsed,
                line_of(*clause),
                Severity::Warning,
                format!("catch block {shape}, which hides the failure; {NARROW_HINT}"),
            ))
        })
        .collect()
}
