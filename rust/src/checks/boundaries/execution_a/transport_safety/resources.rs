use tree_sitter::Node;

use super::super::common::{self, Bindings, compact, keyword_values, positional_arguments, text, unwrapped};
use super::resource_calls::{Kind, ManagedSets, SCOPE_BREAKS, classify_call, fn_sets, in_context_or_return};
use super::{CHECK_ID, TLS_FIX};
use crate::reports::findings::{Finding, Severity};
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
const TLS_KEYWORDS: &[&str] = &["verify", "ssl"];
const TLS_ROOTS: &[&str] = &["httpx", "requests", "aiohttp", "urllib", "urllib3", "ssl"];
const CONNECTORS: &[&str] = &["Client", "AsyncClient", "Session", "ClientSession", "TCPConnector"];
const HTTP_METHODS: &[&str] = &["get", "post", "put", "patch", "delete", "head", "options", "request"];
const PARENS: &[&str] = &["parenthesized_expression"];

type FunctionCalls<'a> = Vec<(Node<'a>, Vec<(Node<'a>, Kind, String, String)>)>;

fn tls_finding(parsed: &ParsedFile, keyword: Node<'_>, bindings: &Bindings, has_tls: bool) -> Option<Finding> {
    let name = text(parsed, keyword.child_by_field_name("name"));
    let value = unwrapped(keyword.child_by_field_name("value"), PARENS)?;
    if !TLS_KEYWORDS.contains(&name) || value.kind() != "false" {
        return None;
    }
    let stops = ["call", "expression_statement", "function_definition"];
    let call = ancestors(keyword)
        .into_iter()
        .find(|ancestor| stops.contains(&ancestor.kind()))
        .filter(|ancestor| ancestor.kind() == "call")?;
    let raw = compact(parsed, call.child_by_field_name("function"));
    let qualified = common::qualified(&raw, bindings).unwrap_or_else(|| raw.clone());
    let tail = common::tail(&raw);
    if !TLS_ROOTS.contains(&qualified.split('.').next().unwrap_or(""))
        && !CONNECTORS.contains(&tail)
        && !(has_tls && HTTP_METHODS.contains(&tail))
    {
        return None;
    }
    Some(common::check_finding!(
        parsed,
        line_of(keyword),
        Severity::Error,
        format!("disables TLS certificate verification ('{name}=False'); {TLS_FIX}"),
    ))
}

pub fn python_tls_findings(parsed: &ParsedFile, bindings: &Bindings) -> Vec<Finding> {
    let has_tls = bindings
        .values()
        .any(|target| TLS_ROOTS.contains(&target.split('.').next().unwrap_or("")));
    parsed
        .nodes_of(&["keyword_argument"])
        .into_iter()
        .filter_map(|keyword| tls_finding(parsed, keyword, bindings, has_tls))
        .collect()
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

fn collect_calls<'a>(parsed: &'a ParsedFile, bindings: &Bindings) -> FunctionCalls<'a> {
    let mut by_function: FunctionCalls<'a> = Vec::new();
    for call in parsed.nodes_of(&["call"]) {
        let Some((kind, label, receiver)) = classify_call(parsed, call, bindings) else {
            continue;
        };
        if in_context_or_return(parsed, call) {
            continue;
        }
        if kind == Kind::Lock && is_nonblocking_or_timed_acquire(parsed, call) && in_conditional_test(call) {
            continue;
        }
        let scope = ancestors(call)
            .into_iter()
            .find(|parent| SCOPE_BREAKS.contains(&parent.kind()));
        let Some(scope) = scope.filter(|scope| scope.kind() == "function_definition") else {
            continue;
        };
        push_call(&mut by_function, scope, call, kind, label, receiver);
    }
    by_function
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

pub fn python_managed_findings(parsed: &ParsedFile, bindings: &Bindings) -> Vec<Finding> {
    collect_calls(parsed, bindings)
        .into_iter()
        .flat_map(|(function, calls)| unmanaged_in_function(parsed, function, calls))
        .collect()
}
