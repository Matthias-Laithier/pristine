mod python_tls;
mod resource_calls;
mod resources;

use tree_sitter::Node;

use crate::checks::boundaries::execution_a::common;
use crate::checks::definitions::{CheckLanguages, FileCheck, FileVisitor, FindingScope, NodeVisitor, VisitorFileCheck};
#[cfg(test)]
use crate::checks::rules::RustCoverage;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::{Language, ParsedFile, line_of, named_children};

const CHECK_ID: &str = "SAFE-19";
const TLS_FIX: &str = "keep TLS certificate verification enabled and configure trusted CA certificates instead";
const RESOURCE_TOKENS: &[&str] = &["open(", "NamedTemporaryFile", "Popen", ".acquire("];
const RUST_KINDS: &[&str] = &["call_expression"];
const SCRIPT_KINDS: &[&str] = &["pair"];
const PYTHON_KINDS: &[&str] = &["keyword_argument", "call"];

pub const CHECK: VisitorFileCheck = VisitorFileCheck {
    check: FileCheck {
        check_id: CHECK_ID,
        anchor: FindingScope::Line,
        title: "Transport and Resource Safety",
        summary: concat!(
            "Disabled TLS verification (Python HTTP/TLS verify=False / ssl=False, JS/TS rejectUnauthorized: false, ",
            "Rust danger_accept_invalid_certs/hostnames(true)), unmanaged Python HTTP clients (httpx.Client, ",
            "httpx.AsyncClient, aiohttp.ClientSession), and bare open(), tempfile.NamedTemporaryFile(), ",
            "subprocess.Popen(), or *.acquire() calls inside functions without a context manager, ExitStack, ",
            "return/yield, attribute storage, or try...finally cleanup. Tests are exempt."
        ),
        languages: CheckLanguages::All,
        run: check_transport_safety,
    },
    visitor: NodeVisitor::Stateful {
        kinds: visitor_kinds,
        start: start_visitor,
    },
};

#[cfg(test)]
pub const RUST_COVERAGE: Option<RustCoverage> = Some(RustCoverage::production(
    "src/tls.rs",
    include_str!("fixtures/rust_tls_verification_overrides_are_errors_source.txt"),
));

fn visitor_kinds(language: Language) -> &'static [&'static str] {
    match language {
        Language::Rust => RUST_KINDS,
        Language::Python => PYTHON_KINDS,
        lang if lang.is_script() => SCRIPT_KINDS,
        _ => &[],
    }
}

fn start_visitor<'a>(parsed: &'a ParsedFile) -> Option<Box<dyn FileVisitor<'a> + 'a>> {
    if parsed.is_test {
        return None;
    }
    match parsed.language {
        Language::Rust => parsed
            .text
            .contains("danger_accept_invalid_")
            .then(|| Box::new(RustTlsVisitor::default()) as Box<dyn FileVisitor<'a> + 'a>),
        lang if lang.is_script() => (parsed.text.contains("rejectUnauthorized") && parsed.text.contains("false"))
            .then(|| Box::new(ScriptTlsVisitor::default()) as Box<dyn FileVisitor<'a> + 'a>),
        Language::Python => start_python(parsed),
        _ => None,
    }
}

fn start_python<'a>(parsed: &'a ParsedFile) -> Option<Box<dyn FileVisitor<'a> + 'a>> {
    let check_tls = parsed.text.contains("False") && (parsed.text.contains("verify") || parsed.text.contains("ssl"));
    let check_managed = (parsed.text.contains("httpx") && parsed.text.contains("Client"))
        || (parsed.text.contains("aiohttp") && parsed.text.contains("ClientSession"))
        || RESOURCE_TOKENS.iter().any(|token| parsed.text.contains(token));
    if !check_tls && !check_managed {
        return None;
    }
    Some(Box::new(resources::PythonTransportVisitor::new(parsed, check_tls)))
}

#[derive(Default)]
struct ScriptTlsVisitor {
    findings: Vec<Finding>,
}

impl<'a> FileVisitor<'a> for ScriptTlsVisitor {
    fn visit(&mut self, parsed: &'a ParsedFile, node: Node<'a>) {
        let is_reject =
            common::text(parsed, node.child_by_field_name("key")).trim_matches(['\'', '"']) == "rejectUnauthorized";
        let is_false = node
            .child_by_field_name("value")
            .is_some_and(|value| value.kind() == "false");
        if is_reject && is_false {
            let message = format!("disables TLS certificate verification ('rejectUnauthorized: false'); {TLS_FIX}");
            self.findings
                .push(common::check_finding!(parsed, line_of(node), Severity::Error, message));
        }
    }

    fn finish(self: Box<Self>, _parsed: &'a ParsedFile, out: &mut Vec<Finding>) {
        out.extend(self.findings);
    }
}

#[derive(Default)]
struct RustTlsVisitor {
    findings: Vec<Finding>,
}

impl<'a> FileVisitor<'a> for RustTlsVisitor {
    fn visit(&mut self, parsed: &'a ParsedFile, node: Node<'a>) {
        if let Some(finding) = rust_tls_finding(parsed, node) {
            self.findings.push(finding);
        }
    }

    fn finish(mut self: Box<Self>, _parsed: &'a ParsedFile, out: &mut Vec<Finding>) {
        self.findings.sort_by_key(|finding| finding.line);
        out.extend(self.findings);
    }
}

fn rust_tls_finding(parsed: &ParsedFile, call: Node<'_>) -> Option<Finding> {
    if common::rust_test_scope(parsed, call) {
        return None;
    }
    let function = call
        .child_by_field_name("function")
        .filter(|function| function.kind() == "field_expression")?;
    let method = common::text(parsed, function.child_by_field_name("field"));
    let enabled = call.child_by_field_name("arguments").is_some_and(|arguments| {
        named_children(arguments)
            .into_iter()
            .find(|node| !matches!(node.kind(), "line_comment" | "block_comment"))
            .is_some_and(|argument| argument.kind() == "boolean_literal" && parsed.node_text(argument) == "true")
    });
    if !matches!(
        method,
        "danger_accept_invalid_certs" | "danger_accept_invalid_hostnames"
    ) || !enabled
    {
        return None;
    }
    let line = line_of(function.child_by_field_name("field").unwrap_or(call));
    Some(common::check_finding!(
        parsed,
        line,
        Severity::Error,
        format!("disables TLS verification ('.{method}(true)'); {TLS_FIX}"),
    ))
}

pub fn check_transport_safety(parsed: &ParsedFile) -> Vec<Finding> {
    CHECK.visitor.run(parsed)
}

#[cfg(test)]
mod tests;
