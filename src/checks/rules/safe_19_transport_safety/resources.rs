use tree_sitter::Node;

use super::CHECK_ID;
use super::python_tls::{has_tls_imports, tls_finding};
use super::resource_calls::{Kind, ManagedSets, SCOPE_BREAKS, classify_call, fn_sets, in_context_or_return};
use crate::checks::boundaries::execution_a::common::{self, Bindings, keyword_values, positional_arguments, unwrapped};
use crate::checks::definitions::FileVisitor;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::python_calls::import_bindings_in;
use crate::syntax::python_scopes::ancestors;
use crate::syntax::{ParsedFile, line_of, named_children};

const CONDITIONAL_TESTS: &[&str] = &[
    "if_statement",
    "elif_clause",
    "while_statement",
    "not_operator",
    "conditional_expression",
];
const CLIENT_FIX: &str =
    "open HTTP clients with 'with' / 'async with' or inject a shared client from the composition root";
const RESOURCE_FIX: &str = "manage resources with 'with' / 'ExitStack' or clean them up in a 'try...finally' block";
const PARENS: &[&str] = &["parenthesized_expression"];

type FunctionCalls<'a> = Vec<(Node<'a>, Vec<(Node<'a>, Kind, String, String)>)>;

pub(super) struct PythonTransportVisitor<'a> {
    bindings: Bindings,
    check_tls: bool,
    has_tls: bool,
    tls_findings: Vec<Finding>,
    by_function: FunctionCalls<'a>,
}

impl<'a> PythonTransportVisitor<'a> {
    pub(super) fn new(parsed: &ParsedFile, check_tls: bool) -> Self {
        let bindings: Bindings = import_bindings_in(&parsed.text, parsed.root()).into_iter().collect();
        let has_tls = check_tls && has_tls_imports(&bindings);
        Self {
            bindings,
            check_tls,
            has_tls,
            tls_findings: Vec::new(),
            by_function: Vec::new(),
        }
    }

    fn visit_call(&mut self, parsed: &'a ParsedFile, call: Node<'a>) {
        let Some((kind, label, receiver)) = classify_call(parsed, call, &self.bindings) else {
            return;
        };
        if in_context_or_return(parsed, call) {
            return;
        }
        if kind == Kind::Lock && is_nonblocking_or_timed_acquire(parsed, call) && in_conditional_test(call) {
            return;
        }
        let scope = ancestors(call)
            .into_iter()
            .find(|parent| SCOPE_BREAKS.contains(&parent.kind()));
        if let Some(scope) = scope.filter(|scope| scope.kind() == "function_definition") {
            push_call(&mut self.by_function, scope, call, kind, label, receiver);
        }
    }
}

impl<'a> FileVisitor<'a> for PythonTransportVisitor<'a> {
    fn visit(&mut self, parsed: &'a ParsedFile, node: Node<'a>) {
        if node.kind() == "keyword_argument" && self.check_tls {
            if let Some(finding) = tls_finding(parsed, node, &self.bindings, self.has_tls) {
                self.tls_findings.push(finding);
            }
            return;
        }
        if node.kind() == "call" {
            self.visit_call(parsed, node);
        }
    }

    fn finish(self: Box<Self>, parsed: &'a ParsedFile, out: &mut Vec<Finding>) {
        out.extend(self.tls_findings);
        for (function, calls) in self.by_function {
            out.extend(unmanaged_in_function(parsed, function, calls));
        }
    }
}

fn is_managed(
    parsed: &ParsedFile,
    kind: Kind,
    label: &str,
    receiver: &str,
    call: Node<'_>,
    sets: &ManagedSets,
) -> bool {
    let local = call.parent().and_then(|parent| {
        parent
            .child_by_field_name("left")
            .filter(|_| parent.kind() == "assignment")
            .filter(|left| left.kind() == "identifier")
    });
    let local_name = local.map(|local| parsed.node_text(local));
    match kind {
        Kind::Client => local_name.is_some_and(|name| sets.managed.contains(name) || sets.closed.contains(name)),
        Kind::Lock => {
            sets.cleaned.contains(receiver)
                || local_name.is_some_and(|name| sets.managed.contains(name) || sets.cleaned.contains(name))
        }
        Kind::Resource => local_name.is_some_and(|name| {
            sets.managed.contains(name)
                || sets.cleaned.contains(name)
                || (label == "subprocess.Popen" && sets.handed.contains(name))
        }),
    }
}

fn is_nonblocking_or_timed_acquire(parsed: &ParsedFile, call: Node<'_>) -> bool {
    let values = call
        .child_by_field_name("arguments")
        .map(named_children)
        .unwrap_or_default();
    let keywords = keyword_values(parsed, &values);
    if keywords.contains_key("timeout")
        || unwrapped(keywords.get("blocking").copied(), PARENS).is_some_and(|blocking| blocking.kind() == "false")
    {
        return true;
    }
    positional_arguments(&values)
        .first()
        .and_then(|first| unwrapped(Some(*first), PARENS))
        .is_some_and(|first| first.kind() == "false")
}

fn in_conditional_test(node: Node<'_>) -> bool {
    for ancestor in ancestors(node) {
        if SCOPE_BREAKS.contains(&ancestor.kind()) || ancestor.kind() == "block" {
            return false;
        }
        if CONDITIONAL_TESTS.contains(&ancestor.kind()) {
            return true;
        }
    }
    false
}

fn push_call<'a>(
    by_function: &mut FunctionCalls<'a>,
    scope: Node<'a>,
    call: Node<'a>,
    kind: Kind,
    label: String,
    receiver: String,
) {
    match by_function.iter().position(|(function, _)| function.id() == scope.id()) {
        Some(index) => by_function[index].1.push((call, kind, label, receiver)),
        None => by_function.push((scope, vec![(call, kind, label, receiver)])),
    }
}

fn unmanaged_in_function<'a>(
    parsed: &ParsedFile,
    function: Node<'a>,
    calls: Vec<(Node<'a>, Kind, String, String)>,
) -> Vec<Finding> {
    let sets = fn_sets(parsed, function);
    calls
        .into_iter()
        .filter(|(call, kind, label, receiver)| !is_managed(parsed, *kind, label, receiver, *call, &sets))
        .map(|(call, kind, label, _)| {
            let (severity, fix) = if kind == Kind::Client {
                (Severity::Error, CLIENT_FIX)
            } else {
                (Severity::Warning, RESOURCE_FIX)
            };
            common::check_finding!(
                parsed,
                line_of(call),
                severity,
                format!("opens '{label}()' without a context manager or close; {fix}"),
            )
        })
        .collect()
}
