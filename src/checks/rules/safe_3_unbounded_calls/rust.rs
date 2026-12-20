use tree_sitter::Node;

use super::CHECK_ID;
use super::rust_timeout::bounded_by_tokio_timeout;
use crate::checks::boundaries::execution_a::common::{self, compact};
use crate::checks::boundaries::execution_a::rust_imports::{
    RustResolver, call_function_node, chain_methods, is_non_production,
};
use crate::checks::definitions::FileVisitor;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::{ParsedFile, line_of};

const REQWEST_FIX: &str = "use reqwest::Client::builder().timeout(...) and reuse the configured client";
const UREQ_FIX: &str =
    "configure a timeout with ureq::AgentBuilder::new().timeout(...) or .timeout(...) on the request";
const STD_TCP_FIX: &str = "use std::net::TcpStream::connect_timeout(&addr, timeout) instead of an unbounded connect";
const TOKIO_TCP_FIX: &str = "wrap tokio::net::TcpStream::connect(...) in tokio::time::timeout(...)";

const REQWEST_NO_TIMEOUT: &[&str] = &[
    "reqwest::Client::new",
    "reqwest::Client::default",
    "reqwest::blocking::Client::new",
    "reqwest::blocking::Client::default",
    "reqwest::blocking::get",
];

const REQWEST_BUILDERS: &[&str] = &[
    "reqwest::Client::builder",
    "reqwest::ClientBuilder::new",
    "reqwest::blocking::Client::builder",
    "reqwest::blocking::ClientBuilder::new",
];

const UREQ_ONE_SHOTS: &[&str] = &[
    "ureq::get",
    "ureq::post",
    "ureq::put",
    "ureq::patch",
    "ureq::delete",
    "ureq::head",
    "ureq::request",
];

const REQWEST_TIMEOUT_METHODS: &[&str] = &["timeout", "read_timeout", "connect_timeout"];
const UREQ_TIMEOUT_METHODS: &[&str] = &["timeout", "timeout_read", "timeout_connect", "timeout_global"];
const BUILDER_TERMINALS: &[&str] = &["build"];
const UREQ_TERMINALS: &[&str] = &["call", "send_string", "send_json", "send_bytes", "send_form", "send"];

#[derive(Clone, Copy)]
enum UnboundedKind {
    Direct(&'static str),
    TimedDirect(&'static str),
    ReqwestBuilder,
    UreqBuilder,
    UreqOneShot,
}

fn classify_call(resolved: &str) -> Option<UnboundedKind> {
    if REQWEST_NO_TIMEOUT.contains(&resolved) {
        return Some(UnboundedKind::Direct(REQWEST_FIX));
    }
    if resolved == "reqwest::get" {
        return Some(UnboundedKind::TimedDirect(REQWEST_FIX));
    }
    if matches!(resolved, "ureq::Agent::new" | "ureq::Agent::new_with_defaults") {
        return Some(UnboundedKind::Direct(UREQ_FIX));
    }
    if resolved == "std::net::TcpStream::connect" {
        return Some(UnboundedKind::Direct(STD_TCP_FIX));
    }
    if resolved == "tokio::net::TcpStream::connect" {
        return Some(UnboundedKind::TimedDirect(TOKIO_TCP_FIX));
    }
    if REQWEST_BUILDERS.contains(&resolved) {
        return Some(UnboundedKind::ReqwestBuilder);
    }
    if resolved == "ureq::AgentBuilder::new" {
        return Some(UnboundedKind::UreqBuilder);
    }
    UREQ_ONE_SHOTS.contains(&resolved).then_some(UnboundedKind::UreqOneShot)
}

fn chain_lacks_timeout(parsed: &ParsedFile, call: Node<'_>, terminals: &[&str], timeout_methods: &[&str]) -> bool {
    let (_, methods) = chain_methods(parsed, call);
    let Some(pos) = methods.iter().position(|method| terminals.contains(method)) else {
        return false;
    };
    !methods[..pos].iter().any(|method| timeout_methods.contains(method))
}

fn call_fix(resolver: &RustResolver<'_>, call: Node<'_>, kind: UnboundedKind) -> Option<&'static str> {
    let parsed = resolver.parsed();
    match kind {
        UnboundedKind::Direct(fix) => Some(fix),
        UnboundedKind::TimedDirect(fix) => (!bounded_by_tokio_timeout(resolver, call)).then_some(fix),
        UnboundedKind::ReqwestBuilder => {
            chain_lacks_timeout(parsed, call, BUILDER_TERMINALS, REQWEST_TIMEOUT_METHODS).then_some(REQWEST_FIX)
        }
        UnboundedKind::UreqBuilder => {
            chain_lacks_timeout(parsed, call, BUILDER_TERMINALS, UREQ_TIMEOUT_METHODS).then_some(UREQ_FIX)
        }
        UnboundedKind::UreqOneShot => {
            chain_lacks_timeout(parsed, call, UREQ_TERMINALS, UREQ_TIMEOUT_METHODS).then_some(UREQ_FIX)
        }
    }
}

fn unbounded_call_finding<'a>(
    parsed: &'a ParsedFile,
    resolver: &mut Option<RustResolver<'a>>,
    call: Node<'_>,
) -> Option<Finding> {
    let function = call_function_node(call)?;
    if function.kind() == "field_expression" {
        return None;
    }
    let resolver = resolver.get_or_insert_with(|| RustResolver::new(parsed));
    let kind = resolver.match_call_function(call, function, classify_call)?;
    if resolver.in_test_scope(call) {
        return None;
    }
    let fix = call_fix(resolver, call, kind)?;
    let callee = compact(parsed, call.child_by_field_name("function"));
    Some(common::check_finding!(
        parsed,
        line_of(call),
        Severity::Error,
        format!("'{callee}' runs without a timeout or deadline; {fix}"),
    ))
}

struct RustUnboundedVisitor<'a> {
    resolver: Option<RustResolver<'a>>,
    findings: Vec<Finding>,
}

impl<'a> FileVisitor<'a> for RustUnboundedVisitor<'a> {
    fn visit(&mut self, parsed: &'a ParsedFile, node: Node<'a>) {
        if let Some(hit) = unbounded_call_finding(parsed, &mut self.resolver, node) {
            self.findings.push(hit);
        }
    }

    fn finish(self: Box<Self>, _parsed: &'a ParsedFile, out: &mut Vec<Finding>) {
        out.extend(self.findings);
    }
}

pub(super) fn start_rust_visitor<'a>(parsed: &'a ParsedFile) -> Option<Box<dyn FileVisitor<'a> + 'a>> {
    if is_non_production(parsed) {
        return None;
    }
    Some(Box::new(RustUnboundedVisitor {
        resolver: None,
        findings: Vec::new(),
    }))
}
