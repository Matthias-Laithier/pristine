use tree_sitter::Node;

use super::super::common;
use super::rust_clients::{STATUS_METHODS, method_call, owner_scope, response_status, rust_clients, unwrap_expression};
use super::{CHECK_ID, Clients, ScopeReads, read_findings};
use crate::checks::boundaries::execution_b::rust_safety::is_in_rust_test_scope;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::python_scopes::ancestors;
use crate::syntax::{ParsedFile, line_of};

const BODY_METHODS: &[&str] = &["json", "text", "bytes"];
const RUST_FIX: &str = "check 'error_for_status()' or 'status()' before reading the response body";

fn in_test_scope(parsed: &ParsedFile, node: Node<'_>) -> bool {
    if is_in_rust_test_scope(parsed, node) {
        return true;
    }
    ancestors(node).into_iter().any(|item| {
        item.kind() == "mod_item"
            && item
                .child_by_field_name("name")
                .is_some_and(|name| parsed.node_text(name) == "tests")
    })
}

fn response_bindings(parsed: &ParsedFile, clients: &Clients) -> Clients {
    let root = parsed.root();
    let mut responses = Clients::default();
    for node in parsed.nodes_of(&["let_declaration"]) {
        if in_test_scope(parsed, node) {
            continue;
        }
        let Some(pattern) = node
            .child_by_field_name("pattern")
            .filter(|node| node.kind() == "identifier")
        else {
            continue;
        };
        let scope = owner_scope(node, root);
        let unchecked = node
            .child_by_field_name("value")
            .is_some_and(|value| response_status(parsed, value, scope, root, clients) == Some(false));
        if unchecked {
            responses
                .entry(scope.id())
                .or_default()
                .insert(parsed.node_text(pattern).to_string());
        }
    }
    responses
}

struct CallScan<'a> {
    parsed: &'a ParsedFile,
    root: Node<'a>,
    clients: &'a Clients,
    responses: &'a Clients,
    checked: Clients,
    reads: ScopeReads,
    findings: Vec<Finding>,
}

impl CallScan<'_> {
    fn record_bound(&mut self, scope: Node<'_>, receiver: Node<'_>, method: &str, call: Node<'_>) {
        let name = self.parsed.node_text(receiver).to_string();
        if !self
            .responses
            .get(&scope.id())
            .is_some_and(|names| names.contains(&name))
        {
            return;
        }
        if STATUS_METHODS.contains(&method) {
            self.checked.entry(scope.id()).or_default().insert(name);
            return;
        }
        let reads = self.reads.entry(scope.id()).or_default();
        if !reads.iter().any(|(known, _)| known == &name) {
            reads.push((name, (line_of(call), method.to_string())));
        }
    }

    fn visit(&mut self, call: Node<'_>) {
        if in_test_scope(self.parsed, call) {
            return;
        }
        let Some((receiver, method)) = method_call(self.parsed, call) else {
            return;
        };
        if !BODY_METHODS.contains(&method) && !STATUS_METHODS.contains(&method) {
            return;
        }
        let method = method.to_string();
        let scope = owner_scope(call, self.root);
        let receiver = unwrap_expression(receiver);
        if receiver.kind() == "identifier" {
            self.record_bound(scope, receiver, &method, call);
            return;
        }
        if BODY_METHODS.contains(&method.as_str())
            && response_status(self.parsed, receiver, scope, self.root, self.clients) == Some(false)
        {
            self.findings.push(common::check_finding!(
                self.parsed,
                line_of(call),
                Severity::Error,
                format!("reads HTTP response '.{method}()' without checking status; {RUST_FIX}"),
            ));
        }
    }
}

fn scan_calls(parsed: &ParsedFile, clients: &Clients, responses: &Clients) -> Vec<Finding> {
    let mut scan = CallScan {
        parsed,
        root: parsed.root(),
        clients,
        responses,
        checked: Clients::default(),
        reads: ScopeReads::default(),
        findings: Vec::new(),
    };
    for call in parsed.nodes_of(&["call_expression"]) {
        scan.visit(call);
    }
    let mut findings = std::mem::take(&mut scan.findings);
    for (scope, reads) in std::mem::take(&mut scan.reads) {
        findings.extend(read_findings(parsed, &scan.checked, scope, reads, |name, method| {
            format!(
                "reads '{name}.{method}()' without checking '{name}.error_for_status()' or '{name}.status()'; {RUST_FIX}"
            )
        }));
    }
    findings
}

pub fn rust_http_responses(parsed: &ParsedFile) -> Vec<Finding> {
    let clients = rust_clients(parsed);
    let responses = response_bindings(parsed, &clients);
    let mut findings = scan_calls(parsed, &clients, &responses);
    findings.sort_by_key(|finding| finding.line);
    findings
}
