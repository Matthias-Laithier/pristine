use tree_sitter::Node;

use super::rust_clients::{
    RustClientEnv, STATUS_METHODS, is_one_shot, method_call, owner_scope, response_status, rust_clients,
    unwrap_expression,
};
use super::{CHECK_ID, Clients, ScopeReads, read_findings};
use crate::checks::boundaries::execution_a::common;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::is_in_rust_test_scope;
use crate::syntax::{ParsedFile, line_of};

const BODY_METHODS: &[&str] = &["json", "text", "bytes"];
const RUST_FIX: &str = "check 'error_for_status()' or 'status()' before reading the response body";

fn in_test_scope(parsed: &ParsedFile, node: Node<'_>, has_tests_mod: bool) -> bool {
    if is_in_rust_test_scope(parsed, node) {
        return true;
    }
    has_tests_mod
        && std::iter::successors(node.parent(), |item| item.parent()).any(|item| {
            item.kind() == "mod_item"
                && item
                    .child_by_field_name("name")
                    .is_some_and(|name| parsed.node_text(name) == "tests")
        })
}

fn may_be_unchecked_response(parsed: &ParsedFile, value: Node<'_>) -> bool {
    let unwrapped = unwrap_expression(value);
    if unwrapped.kind() != "call_expression" {
        return false;
    }
    is_one_shot(parsed, unwrapped) || method_call(parsed, unwrapped).is_some_and(|(_, method)| method == "send")
}

fn response_bindings(parsed: &ParsedFile, env: &RustClientEnv, has_tests_mod: bool) -> Clients {
    let root = parsed.root();
    let mut responses = Clients::default();
    for node in parsed.nodes_of(&["let_declaration"]) {
        let Some(pattern) = node
            .child_by_field_name("pattern")
            .filter(|node| node.kind() == "identifier")
        else {
            continue;
        };
        let Some(value) = node
            .child_by_field_name("value")
            .filter(|value| may_be_unchecked_response(parsed, *value))
        else {
            continue;
        };
        if in_test_scope(parsed, node, has_tests_mod) {
            continue;
        }
        let scope = owner_scope(node, root);
        if response_status(parsed, value, scope, root, env) == Some(false) {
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
    env: &'a RustClientEnv,
    has_tests_mod: bool,
    responses: &'a Clients,
    checked: Clients,
    reads: ScopeReads,
    findings: Vec<Finding>,
}

impl CallScan<'_> {
    fn record_bound(&mut self, scope: Node<'_>, receiver: Node<'_>, method: &str, call: Node<'_>) {
        let name = self.parsed.node_text(receiver);
        if !self
            .responses
            .get(&scope.id())
            .is_some_and(|names| names.contains(name))
        {
            return;
        }
        if STATUS_METHODS.contains(&method) {
            self.checked.entry(scope.id()).or_default().insert(name.to_string());
            return;
        }
        let reads = self.reads.entry(scope.id()).or_default();
        if !reads.iter().any(|(known, _)| known == name) {
            reads.push((name.to_string(), (line_of(call), method.to_string())));
        }
    }

    fn visit_inline(&mut self, call: Node<'_>, receiver: Node<'_>, method: &str) {
        if !may_be_unchecked_response(self.parsed, receiver) || in_test_scope(self.parsed, call, self.has_tests_mod) {
            return;
        }
        let scope = owner_scope(call, self.root);
        if response_status(self.parsed, receiver, scope, self.root, self.env) == Some(false) {
            self.findings.push(common::check_finding!(
                self.parsed,
                line_of(call),
                Severity::Error,
                format!("reads HTTP response '.{method}()' without checking status; {RUST_FIX}"),
            ));
        }
    }

    fn visit(&mut self, call: Node<'_>) {
        let Some((receiver, method)) = method_call(self.parsed, call) else {
            return;
        };
        let is_body = BODY_METHODS.contains(&method);
        if !is_body && !STATUS_METHODS.contains(&method) {
            return;
        }
        let receiver = unwrap_expression(receiver);
        if receiver.kind() == "identifier" {
            if !self.responses.is_empty() && !in_test_scope(self.parsed, call, self.has_tests_mod) {
                let scope = owner_scope(call, self.root);
                self.record_bound(scope, receiver, method, call);
            }
            return;
        }
        if is_body {
            self.visit_inline(call, receiver, method);
        }
    }
}

fn scan_calls(parsed: &ParsedFile, env: &RustClientEnv, has_tests_mod: bool, responses: &Clients) -> Vec<Finding> {
    let mut scan = CallScan {
        parsed,
        root: parsed.root(),
        env,
        has_tests_mod,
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
    let env = rust_clients(parsed);
    let has_tests_mod = parsed.text.contains("tests");
    let responses = response_bindings(parsed, &env, has_tests_mod);
    let mut findings = scan_calls(parsed, &env, has_tests_mod, &responses);
    findings.sort_by_key(|finding| finding.line);
    findings
}
