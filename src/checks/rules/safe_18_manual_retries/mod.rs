mod finding;
mod rust;
mod scripts;

#[cfg(test)]
mod tests;

use tree_sitter::Node;

use crate::checks::boundaries::execution_a::common::{self, Bindings};
use crate::checks::definitions::{CheckLanguages, FileCheck, FileVisitor, FindingScope, NodeVisitor, VisitorFileCheck};
#[cfg(test)]
use crate::checks::rules::RustCoverage;
use crate::reports::findings::Finding;
use crate::syntax::parsing::owned_nodes;
use crate::syntax::{Language, ParsedFile, named_children};

const EXIT_KINDS: &[&str] = &["return_statement", "break_statement"];
const PYTHON_LOOPS: &[&str] = &["for_statement", "while_statement"];
const PYTHON_SCOPE_STOPS: &[&str] = &["function_definition", "lambda", "class_definition"];
const PYTHON_SLEEPS: &[&str] = &["time.sleep", "asyncio.sleep", "anyio.sleep", "trio.sleep"];
const PYTHON_SLEEP_ROOTS: &[&str] = &["time", "asyncio", "anyio", "trio"];
const PYTHON_FIX: &str = "use tenacity (@retry(...) / AsyncRetrying) instead of manual try/except sleep loops";

pub const CHECK: VisitorFileCheck = VisitorFileCheck {
    check: FileCheck {
        check_id: finding::CHECK_ID,
        anchor: FindingScope::Line,
        title: "Hand-Rolled Retry Loops",
        summary: concat!(
            "Manual retry loops combining for/while with error handling and sleep/backoff or explicit retry counters. ",
            "Python should use tenacity (@retry / AsyncRetrying); JS/TS and Rust should use bounded retry helpers. ",
            "Tests are exempt."
        ),
        languages: CheckLanguages::All,
        run: check_manual_retries,
    },
    visitor: NodeVisitor::Stateful {
        kinds: visitor_kinds,
        start: start_visitor,
    },
};

#[cfg(test)]
pub const RUST_COVERAGE: Option<RustCoverage> = Some(RustCoverage::production(
    "src/retry.rs",
    concat!(
        "async fn retry(client: &Client, url: &str) -> Result<Response, Error> {\n",
        "    for _ in 0..3 {\n",
        "        match client.get(url).send().await {\n",
        "            Ok(resp) => return Ok(resp),\n",
        "            Err(_) => { tokio::time::sleep(Duration::from_millis(50)).await; continue; }\n",
        "        }\n",
        "    }\n",
        "    Err(Error)\n",
        "}\n",
    ),
));

fn visitor_kinds(language: Language) -> &'static [&'static str] {
    match language {
        Language::Python => PYTHON_LOOPS,
        language if language.is_script() => scripts::SCRIPT_LOOPS,
        Language::Rust => rust::LOOP_KINDS,
        _ => &[],
    }
}

pub(super) fn try_exits_on_success(try_node: Node<'_>, stops: &[&str]) -> bool {
    try_node.child_by_field_name("body").is_some_and(|body| {
        owned_nodes(body, stops)
            .iter()
            .any(|node| EXIT_KINDS.contains(&node.kind()))
    })
}

fn is_python_sleep(parsed: &ParsedFile, node: Node<'_>, bindings: &Bindings) -> bool {
    node.kind() == "call"
        && common::qualified(&common::callee(parsed, node), bindings)
            .is_some_and(|qualified| PYTHON_SLEEPS.contains(&qualified.as_str()))
}

fn try_is_python_retry(try_node: Node<'_>, loop_has_sleep: bool, parsed: &ParsedFile, bindings: &Bindings) -> bool {
    let excepts: Vec<Node<'_>> = named_children(try_node)
        .into_iter()
        .filter(|child| child.kind() == "except_clause")
        .collect();
    if excepts.is_empty() {
        return false;
    }
    excepts.into_iter().any(|clause| {
        owned_nodes(clause, PYTHON_SCOPE_STOPS)
            .into_iter()
            .any(|node| is_python_sleep(parsed, node, bindings))
    }) || (loop_has_sleep && try_exits_on_success(try_node, PYTHON_SCOPE_STOPS))
}

fn is_python_retry_loop(loop_node: Node<'_>, parsed: &ParsedFile, bindings: &Bindings) -> bool {
    let mut stops: Vec<&str> = PYTHON_SCOPE_STOPS.to_vec();
    stops.extend(PYTHON_LOOPS);
    let owned = owned_nodes(loop_node, &stops);
    let tries: Vec<Node<'_>> = owned
        .iter()
        .copied()
        .filter(|node| node.kind() == "try_statement")
        .collect();
    if tries.is_empty() {
        return false;
    }
    let loop_has_sleep = owned.iter().any(|node| is_python_sleep(parsed, *node, bindings));
    tries
        .into_iter()
        .any(|try_node| try_is_python_retry(try_node, loop_has_sleep, parsed, bindings))
}

struct PythonRetryVisitor {
    bindings: Bindings,
    findings: Vec<Finding>,
}

impl<'a> FileVisitor<'a> for PythonRetryVisitor {
    fn visit(&mut self, parsed: &'a ParsedFile, node: Node<'a>) {
        if is_python_retry_loop(node, parsed, &self.bindings) {
            self.findings.push(finding::retry(parsed, node, PYTHON_FIX));
        }
    }

    fn finish(self: Box<Self>, _parsed: &'a ParsedFile, out: &mut Vec<Finding>) {
        out.extend(self.findings);
    }
}

fn start_python_visitor<'a>(parsed: &'a ParsedFile) -> Option<Box<dyn FileVisitor<'a> + 'a>> {
    let bindings = common::python_bindings(parsed);
    if !bindings
        .values()
        .any(|target| PYTHON_SLEEP_ROOTS.contains(&target.split('.').next().unwrap_or("")))
    {
        return None;
    }
    Some(Box::new(PythonRetryVisitor {
        bindings,
        findings: Vec::new(),
    }))
}

fn may_retry_manually(parsed: &ParsedFile) -> bool {
    if parsed.is_test {
        return false;
    }
    match parsed.language {
        Language::Python => {
            parsed.text.contains("sleep") && parsed.text.contains("except") && parsed.text.contains("try")
        }
        language if language.is_script() => {
            parsed.text.contains("setTimeout") && parsed.text.contains("catch") && parsed.text.contains("try")
        }
        Language::Rust => rust::may_retry(parsed),
        _ => false,
    }
}

fn start_visitor<'a>(parsed: &'a ParsedFile) -> Option<Box<dyn FileVisitor<'a> + 'a>> {
    if !may_retry_manually(parsed) {
        return None;
    }
    match parsed.language {
        Language::Python => start_python_visitor(parsed),
        language if language.is_script() => Some(scripts::start_script_visitor()),
        Language::Rust => Some(rust::start_rust_visitor()),
        _ => None,
    }
}

pub fn check_manual_retries(parsed: &ParsedFile) -> Vec<Finding> {
    CHECK.visitor.run(parsed)
}
