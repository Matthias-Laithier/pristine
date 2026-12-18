use rustc_hash::FxHashMap;
use tree_sitter::Node;

use super::super::common::{self, Bindings, compact};
use super::primitives::{Primitives, collect_primitives, is_blocking_primitive};
use super::{
    BLOCKING_CALLS, BLOCKING_ROOTS, CHECK_ID, OFFLOAD_CALLS, OFFLOAD_SUFFIXES, PATH_IO_METHODS, PYTHON_CALL_HINTS,
};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::parsing::{function_name, is_async};
use crate::syntax::python_scopes::ancestors;
use crate::syntax::{NESTED_SCOPE_KINDS, ParsedFile, line_of};

fn is_offload(parsed: &ParsedFile, call: Node<'_>, bindings: &Bindings) -> bool {
    let callee = compact(parsed, call.child_by_field_name("function"));
    callee == "run_in_threadpool"
        || OFFLOAD_SUFFIXES.iter().any(|suffix| callee.ends_with(suffix))
        || common::qualified(&callee, bindings).is_some_and(|qualified| OFFLOAD_CALLS.contains(&qualified.as_str()))
}

fn blocking_scope<'a>(parsed: &ParsedFile, call: Node<'a>, bindings: &Bindings) -> Option<Node<'a>> {
    let mut child = call;
    for parent in ancestors(call) {
        if NESTED_SCOPE_KINDS.contains(&parent.kind()) {
            return (is_async(parent) && parent.child_by_field_name("body") == Some(child)).then_some(parent);
        }
        if parent.kind() == "call" && is_offload(parsed, parent, bindings) {
            return None;
        }
        child = parent;
    }
    None
}

fn is_sync_file_io(parsed: &ParsedFile, callee: &str, bindings: &Bindings, has_pathlib: bool) -> bool {
    if parsed.is_test || parsed.pure_path().file_name().is_some_and(|name| name == "__main__.py") {
        return false;
    }
    if callee == "open" {
        return bindings.get("open").is_none_or(|target| target == "builtins.open");
    }
    let Some((_, method)) = callee.rsplit_once('.') else {
        return false;
    };
    has_pathlib && PATH_IO_METHODS.contains(&method)
}

struct PythonScan<'a> {
    parsed: &'a ParsedFile,
    bindings: &'a Bindings,
    blocking: Bindings,
    has_pathlib: bool,
    base: Option<Primitives>,
    cache: FxHashMap<usize, Primitives>,
    findings: Vec<(Node<'a>, Finding)>,
}

impl<'a> PythonScan<'a> {
    fn possible(&self, raw: &str) -> bool {
        self.blocking.keys().any(|name| raw.contains(name.as_str()))
            || PYTHON_CALL_HINTS.iter().any(|hint| raw.contains(*hint))
            || (self.has_pathlib && PATH_IO_METHODS.iter().any(|method| raw.contains(*method)))
    }

    fn classification(&self, callee: &str) -> Option<bool> {
        if common::qualified(callee, &self.blocking)
            .is_some_and(|qualified| BLOCKING_CALLS.contains(qualified.as_str()))
        {
            return Some(true);
        }
        if is_sync_file_io(self.parsed, callee, self.bindings, self.has_pathlib) {
            return Some(true);
        }
        callee
            .rsplit_once('.')
            .is_some_and(|(_, method)| matches!(method, "acquire" | "get" | "put" | "result"))
            .then_some(false)
    }

    fn is_hit(&mut self, call: Node<'_>, scope: Node<'_>, callee: &str, direct_or_file: bool) -> bool {
        if direct_or_file {
            return true;
        }
        let parsed = self.parsed;
        let bindings = self.bindings;
        let base = self
            .base
            .get_or_insert_with(|| collect_primitives(parsed, parsed.root(), bindings));
        let primitives = self
            .cache
            .entry(scope.id())
            .or_insert_with(|| base.merge(&collect_primitives(parsed, scope, bindings)));
        is_blocking_primitive(parsed, call, callee, primitives)
    }

    fn visit(&mut self, call: Node<'a>) {
        let Some(function) = call.child_by_field_name("function") else {
            return;
        };
        if !self.possible(self.parsed.node_text(function)) {
            return;
        }
        let callee = compact(self.parsed, Some(function));
        let Some(direct_or_file) = self.classification(&callee) else {
            return;
        };
        let Some(scope) = blocking_scope(self.parsed, call, self.bindings) else {
            return;
        };
        if !self.is_hit(call, scope, &callee, direct_or_file) {
            return;
        }
        let message = format!(
            "'{callee}' blocks the event loop inside async function '{}'; await an async API, or offload the call with asyncio.to_thread",
            function_name(&self.parsed.text, scope)
        );
        self.findings.push((
            call,
            common::check_finding!(self.parsed, line_of(call), Severity::Error, message),
        ));
    }
}

pub fn python_blocking_findings(parsed: &ParsedFile) -> Vec<Finding> {
    if !parsed.nodes_of(&["function_definition"]).into_iter().any(is_async) {
        return Vec::new();
    }
    let bindings = common::python_bindings(parsed);
    let blocking: Bindings = bindings
        .iter()
        .filter(|(_, target)| BLOCKING_ROOTS.contains(target.split('.').next().unwrap_or("")))
        .map(|(name, target)| (name.clone(), target.clone()))
        .collect();
    let has_pathlib = bindings
        .values()
        .any(|target| target.split('.').next().unwrap_or("") == "pathlib");
    let mut scan = PythonScan {
        parsed,
        bindings: &bindings,
        blocking,
        has_pathlib,
        base: None,
        cache: FxHashMap::default(),
        findings: Vec::new(),
    };
    for call in parsed.nodes_of(&["call"]) {
        scan.visit(call);
    }
    scan.findings
        .sort_by_key(|(node, finding)| (finding.line, std::cmp::Reverse(node.end_byte()), node.start_byte()));
    scan.findings.into_iter().map(|(_, finding)| finding).collect()
}
