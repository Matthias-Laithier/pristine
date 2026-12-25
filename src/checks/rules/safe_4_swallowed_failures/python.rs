use rustc_hash::FxHashSet;
use tree_sitter::Node;

use super::python_scope::python_scope;
use super::verdicts::{is_default_return_candidate, logged_default};
use super::{CHECK_ID, HandlerScope, NARROW_HINT, PROPAGATE_HINT};
use crate::checks::boundaries::execution_a::common::{
    self, body_text, call_function, first_child_if, normalized, statements_of,
};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::fields::{child_by_field_id, field_ids};
use crate::syntax::parsing::subtree_nodes;
use crate::syntax::{CALL_KINDS, Language, ParsedFile, kind_name, line_of, named_children};

const EXPECTED_EXCEPTIONS: &[&str] = &[
    "FileNotFoundError",
    "FileExistsError",
    "ProcessLookupError",
    "StopIteration",
    "StopAsyncIteration",
    "CancelledError",
    "ImportError",
    "ModuleNotFoundError",
    "NameError",
    "KeyboardInterrupt",
    "EOFError",
    "Empty",
    "QueueEmpty",
];
const FAILING_ASSERTIONS: &[&str] = &["fail", "pytest.fail"];
const ASSERTION_CATCHERS: &[&str] = &["", "BaseException", "AssertionError"];
const BROAD_EXCEPTIONS: &[&str] = &["", "Exception", "BaseException"];
const SILENT_BODIES: &[&str] = &["pass", "..."];
const EMPTY_RESULT_BODIES: &[&str] = &[
    "continue",
    "return",
    "return None",
    "return []",
    "return {}",
    "return \"\"",
    "return ''",
    "return ()",
    "return set()",
    "return False",
];
const LOGGED_DEFAULT_EXTRAS: &[&str] = &["return 0"];

pub fn python_logged_defaults() -> FxHashSet<&'static str> {
    EMPTY_RESULT_BODIES
        .iter()
        .copied()
        .filter(|body| *body != "continue" && *body != "return")
        .chain(LOGGED_DEFAULT_EXTRAS.iter().copied())
        .collect()
}

fn asserts_failure(parsed: &ParsedFile, clause: Node<'_>, names: &FxHashSet<String>) -> bool {
    if names.iter().any(|name| ASSERTION_CATCHERS.contains(&name.as_str())) {
        return false;
    }
    let Some(attempt) = clause.parent() else {
        return false;
    };
    let bodies: Vec<Node<'_>> = named_children(attempt)
        .into_iter()
        .filter(|child| kind_name(Language::Python, child.kind_id()) == "block")
        .collect();
    let statements = bodies.first().map(|body| statements_of(*body)).unwrap_or_default();
    let Some(last) = statements.last() else {
        return false;
    };
    let call = if kind_name(Language::Python, last.kind_id()) == "expression_statement" {
        named_children(*last).into_iter().next()
    } else {
        Some(*last)
    };
    let Some(call) = call else {
        return false;
    };
    CALL_KINDS.contains(&kind_name(Language::Python, call.kind_id()))
        && FAILING_ASSERTIONS.contains(&normalized(parsed, call).split('(').next().unwrap_or(""))
}

pub fn caught_names(parsed: &ParsedFile, caught: Option<Node<'_>>) -> FxHashSet<String> {
    let caught = caught.map(|node| first_child_if(node, &["as_pattern"]));
    let Some(caught) = caught else {
        return [String::new()].into_iter().collect();
    };
    normalized(parsed, caught)
        .trim_matches(|ch| matches!(ch, '(' | ')'))
        .split(',')
        .map(|name| name.trim().rsplit('.').next().unwrap_or(name.trim()).to_string())
        .collect()
}

fn discards_unexpected(clause: Node<'_>, names: &FxHashSet<String>) -> bool {
    if names.iter().all(|name| EXPECTED_EXCEPTIONS.contains(&name.as_str())) {
        return false;
    }
    let falls_back = clause.parent().is_some_and(|attempt| {
        let Some(body) = child_by_field_id(attempt, field_ids(Language::Python).body) else {
            return false;
        };
        named_children(attempt)
            .iter()
            .any(|child| kind_name(Language::Python, child.kind_id()) == "else_clause")
            || subtree_nodes(body)
                .into_iter()
                .any(|node| kind_name(Language::Python, node.kind_id()) == "return_statement")
    });
    !falls_back
}

pub fn python_verdict(
    parsed: &ParsedFile,
    clause: Node<'_>,
    names: &FxHashSet<String>,
    body: Option<&str>,
) -> Option<(Severity, String)> {
    let body = body?;
    let silent = SILENT_BODIES.contains(&body);
    if (!silent && !EMPTY_RESULT_BODIES.contains(&body)) || asserts_failure(parsed, clause, names) {
        return None;
    }
    let is_broad = names.iter().any(|name| BROAD_EXCEPTIONS.contains(&name.as_str()));
    match (silent, is_broad) {
        (true, true) => Some((
            Severity::Error,
            format!("swallows every failure with '{body}'; catch only what this code can recover from"),
        )),
        (true, false) if discards_unexpected(clause, names) => Some((
            Severity::Warning,
            format!("discards the failure with '{body}'; {PROPAGATE_HINT}, or state it with suppress"),
        )),
        (false, true) => Some((
            Severity::Warning,
            format!("turns every failure into '{body}'; {PROPAGATE_HINT}"),
        )),
        _ => None,
    }
}

pub fn logged_verdict(
    parsed: &ParsedFile,
    names: &FxHashSet<String>,
    statements: &[Node<'_>],
    defaults: &FxHashSet<&'static str>,
    returned: &FxHashSet<String>,
    scope: &mut Option<HandlerScope>,
) -> Option<(Severity, String)> {
    if statements.len() <= 1 || !names.iter().any(|name| BROAD_EXCEPTIONS.contains(&name.as_str())) {
        return None;
    }
    let last = *statements.last()?;
    let candidate = is_default_return_candidate(parsed, last, defaults)?;
    let log_fns: Vec<Node<'_>> = statements[..statements.len() - 1]
        .iter()
        .map(|statement| call_function(*statement))
        .collect::<Option<_>>()?;
    let scope = scope.get_or_insert_with(|| python_scope(parsed, returned));
    let result = logged_default(parsed, &log_fns, &candidate, defaults, scope)?;
    Some((
        Severity::Warning,
        format!("only logs, then does '{result}', which hides the failure; {NARROW_HINT}"),
    ))
}

pub(super) fn clause_finding(
    parsed: &ParsedFile,
    clause: Node<'_>,
    defaults: &FxHashSet<&'static str>,
    returned: &FxHashSet<String>,
    scope: &mut Option<HandlerScope>,
) -> Option<Finding> {
    let caught = child_by_field_id(clause, field_ids(Language::Python).value);
    let block = named_children(clause).last().copied()?;
    let names = caught_names(parsed, caught);
    let statements = statements_of(block);
    let body = body_text(parsed, &statements);
    let verdict = python_verdict(parsed, clause, &names, body.as_deref())
        .or_else(|| logged_verdict(parsed, &names, &statements, defaults, returned, scope))?;
    let (severity, detail) = verdict;
    let head = common::exception_head(parsed, caught);
    Some(common::check_finding!(
        parsed,
        line_of(clause),
        severity,
        format!("'{head}' {detail}"),
    ))
}
