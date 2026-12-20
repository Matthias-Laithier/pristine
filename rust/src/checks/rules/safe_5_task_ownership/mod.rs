mod python;
mod rust;
mod rust_cancel;
mod rust_futures;
mod scripts;

#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::sync::LazyLock;

use aho_corasick::AhoCorasick;
use tree_sitter::Node;

use crate::checks::boundaries::execution_a::rust_imports;
use crate::checks::definitions::{CheckLanguages, FileCheck, FileVisitor, FindingScope, NodeVisitor, VisitorFileCheck};
#[cfg(test)]
use crate::checks::rules::RustCoverage;
use crate::reports::findings::Finding;
use crate::syntax::{Language, ParsedFile};

const CHECK_ID: &str = "SAFE-5";
const PYTHON_KINDS: &[&str] = &["call", "except_clause"];
const SCRIPT_KINDS: &[&str] = &["expression_statement"];
const RUST_KINDS: &[&str] = &["call_expression", "async_block"];

pub const CHECK: VisitorFileCheck = VisitorFileCheck {
    check: FileCheck {
        check_id: CHECK_ID,
        anchor: FindingScope::Line,
        title: "Dropped Tasks and Cancellation",
        summary: concat!(
            "Python asyncio tasks created and dropped as a bare statement, and except clauses that catch CancelledError, ",
            "or BaseException in an async def, without re-raising it. JS/TS bare calls to imported axios, node-fetch/undici ",
            "fetch, and Node fs/timers promise APIs; assigned, returned, awaited and explicitly handled promises are exempt. ",
            "Rust dropped tokio/async_std/smol/std::thread spawn handles (bare, `_`-assigned, or `drop(...)`, including ",
            "imported aliases), discarded async blocks and known tokio/reqwest/futures futures, and ineffective cancellation ",
            "(dropping a JoinHandle without aborting or passing a JoinHandle by value to tokio::time::timeout); named, ",
            "returned, awaited, collected, aborted, borrowed-for-timeout handles and test/support scopes are exempt. ",
            "Generic floating promises and cancellation equivalence are not inferred."
        ),
        languages: CheckLanguages::All,
        run: check_task_ownership,
    },
    visitor: NodeVisitor::Stateful {
        kinds: visitor_kinds,
        start: start_visitor,
    },
};

#[cfg(test)]
pub const RUST_COVERAGE: Option<RustCoverage> = Some(RustCoverage::production(
    "src/tasks.rs",
    "async fn launch() {\n    tokio::spawn(async { work().await });\n}\n",
));

static RUST_TASK_PREFILTER: LazyLock<Option<AhoCorasick>> =
    LazyLock::new(|| AhoCorasick::new(["spawn", "async", "tokio", "reqwest", "futures"]).ok());

fn visitor_kinds(language: Language) -> &'static [&'static str] {
    match language {
        Language::Python => PYTHON_KINDS,
        language if language.is_script() => SCRIPT_KINDS,
        Language::Rust => RUST_KINDS,
        _ => &[],
    }
}

struct PythonTaskVisitor<'a> {
    has_tasks: bool,
    has_cancel: bool,
    bindings: &'a HashMap<String, String>,
    findings: Vec<Finding>,
}

impl<'a> FileVisitor<'a> for PythonTaskVisitor<'a> {
    fn visit(&mut self, parsed: &'a ParsedFile, node: Node<'a>) {
        let hit = match node.kind() {
            "call" if self.has_tasks => python::dropped_task(parsed, node, self.bindings),
            "except_clause" if self.has_cancel => python::cancellation_finding(parsed, node, self.bindings),
            _ => None,
        };
        if let Some(finding) = hit {
            self.findings.push(finding);
        }
    }

    fn finish(mut self: Box<Self>, _parsed: &'a ParsedFile, out: &mut Vec<Finding>) {
        self.findings.sort_by_key(|finding| finding.line);
        out.extend(self.findings);
    }
}

fn start_rust<'a>(parsed: &'a ParsedFile) -> Option<Box<dyn FileVisitor<'a> + 'a>> {
    if rust_imports::is_non_production(parsed)
        || !RUST_TASK_PREFILTER
            .as_ref()
            .is_some_and(|ac| ac.is_match(parsed.bytes()))
    {
        return None;
    }
    rust::start_rust_visitor(parsed)
}

fn start_python<'a>(parsed: &'a ParsedFile) -> Option<Box<dyn FileVisitor<'a> + 'a>> {
    let has_tasks = parsed.text.contains("create_task") || parsed.text.contains("ensure_future");
    let has_cancel = parsed.text.contains("async") && parsed.text.contains("except");
    if !has_tasks && !has_cancel {
        return None;
    }
    Some(Box::new(PythonTaskVisitor {
        has_tasks,
        has_cancel,
        bindings: parsed.import_bindings_ref(),
        findings: Vec::new(),
    }))
}

fn start_visitor<'a>(parsed: &'a ParsedFile) -> Option<Box<dyn FileVisitor<'a> + 'a>> {
    match parsed.language {
        Language::Rust => start_rust(parsed),
        language if language.is_script() => scripts::start_script_visitor(parsed),
        Language::Python => start_python(parsed),
        _ => None,
    }
}

pub fn check_task_ownership(parsed: &ParsedFile) -> Vec<Finding> {
    CHECK.visitor.run(parsed)
}
