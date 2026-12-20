use rustc_hash::FxHashSet;
use tree_sitter::Node;

use super::python_bindings::{
    HTTP_LIBRARIES, binding_parts, client_vars_by_scope, is_http_call, owner_scope, scope_clients,
};
use super::{CHECK_ID, Clients, ScopeReads, read_findings};
use crate::checks::boundaries::execution_a::common::{self, Bindings, text};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::{ParsedFile, line_of};

const BODY_MEMBERS: &[&str] = &["json", "text", "content"];
const STATUS_CHECKS: &[&str] = &[
    "raise_for_status",
    "status_code",
    "status",
    "is_success",
    "is_error",
    "ok",
];
const HTTP_FIX: &str = "check 'raise_for_status()' or 'status_code' before reading the response body";

fn inline_read_finding(
    parsed: &ParsedFile,
    node: Node<'_>,
    member: &str,
    object: Option<Node<'_>>,
    bindings: &Bindings,
    client_vars: &FxHashSet<String>,
) -> Option<Finding> {
    if !BODY_MEMBERS.contains(&member) || !is_http_call(parsed, object, bindings, client_vars) {
        return None;
    }
    Some(common::check_finding!(
        parsed,
        line_of(node),
        Severity::Error,
        format!("reads HTTP response '.{member}' without checking status; {HTTP_FIX}"),
    ))
}

struct AttributeScan<'a> {
    parsed: &'a ParsedFile,
    bindings: &'a Bindings,
    clients_by_scope: &'a Clients,
    responses: &'a Clients,
    root: Node<'a>,
    checked: Clients,
    first_read: ScopeReads,
    findings: Vec<Finding>,
}

impl AttributeScan<'_> {
    fn record_response(&mut self, scope: usize, name: &str, member: &str, node: Node<'_>) {
        if STATUS_CHECKS.contains(&member) {
            self.checked.entry(scope).or_default().insert(name.to_string());
            return;
        }
        let reads = self.first_read.entry(scope).or_default();
        if !reads.iter().any(|(known, _)| known == name) {
            reads.push((name.to_string(), (line_of(node), member.to_string())));
        }
    }

    fn visit(&mut self, node: Node<'_>) {
        let member = text(self.parsed, node.child_by_field_name("attribute"));
        if !BODY_MEMBERS.contains(&member) && !STATUS_CHECKS.contains(&member) {
            return;
        }
        let Some(scope_node) = owner_scope(node, self.root) else {
            return;
        };
        let scope = scope_node.id();
        let object = node.child_by_field_name("object");
        let module = self.clients_by_scope.get(&self.root.id()).cloned().unwrap_or_default();
        let clients = scope_clients(self.clients_by_scope, scope_node, self.root, &module);
        if let Some(finding) = inline_read_finding(self.parsed, node, member, object, self.bindings, &clients) {
            self.findings.push(finding);
        }
        let Some(object) = object.filter(|object| object.kind() == "identifier") else {
            return;
        };
        let name = self.parsed.node_text(object);
        if !self.responses.get(&scope).is_some_and(|names| names.contains(name)) {
            return;
        }
        self.record_response(scope, name, member, node);
    }
}

fn scan_attributes(
    parsed: &ParsedFile,
    bindings: &Bindings,
    clients_by_scope: &Clients,
    responses: &Clients,
) -> Vec<Finding> {
    let mut scan = AttributeScan {
        parsed,
        bindings,
        clients_by_scope,
        responses,
        root: parsed.root(),
        checked: Clients::default(),
        first_read: ScopeReads::default(),
        findings: Vec::new(),
    };
    for node in parsed.nodes_of(&["attribute"]) {
        scan.visit(node);
    }
    let mut findings = std::mem::take(&mut scan.findings);
    for (scope, reads) in std::mem::take(&mut scan.first_read) {
        findings.extend(read_findings(scan.parsed, &scan.checked, scope, reads, |name, member| {
            format!(
                "reads '{name}.{member}' without checking '{name}.raise_for_status()' or '{name}.status_code'; {HTTP_FIX}"
            )
        }));
    }
    findings
}

pub fn python_http_responses(parsed: &ParsedFile) -> Vec<Finding> {
    let bindings = common::python_bindings(parsed);
    if !bindings
        .values()
        .any(|target| HTTP_LIBRARIES.contains(&target.split('.').next().unwrap_or("")))
    {
        return Vec::new();
    }
    let root = parsed.root();
    let binding_nodes = parsed.nodes_of(&["assignment", "as_pattern"]);
    let clients_by_scope = client_vars_by_scope(parsed, &bindings, &binding_nodes, root);
    let module_clients = clients_by_scope.get(&root.id()).cloned().unwrap_or_default();
    let mut responses = Clients::default();
    for node in &binding_nodes {
        let Some(parts) = binding_parts(parsed, *node) else {
            continue;
        };
        let Some(scope) = owner_scope(*node, root) else {
            continue;
        };
        let clients = scope_clients(&clients_by_scope, scope, root, &module_clients);
        if is_http_call(parsed, parts.value, &bindings, &clients) {
            responses.entry(scope.id()).or_default().insert(parts.name);
        }
    }
    let mut findings = scan_attributes(parsed, &bindings, &clients_by_scope, &responses);
    findings.sort_by_key(|finding| finding.line);
    findings
}
