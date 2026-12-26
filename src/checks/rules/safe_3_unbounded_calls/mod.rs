mod python;
mod python_calls;
mod rust;
mod rust_timeout;
mod script_browser;
mod scripts;

#[cfg(test)]
mod rust_tests;
#[cfg(test)]
mod rust_timeout_tests;
#[cfg(test)]
mod tests;

use crate::checks::definitions::{CheckLanguages, FileCheck, FileVisitor, FindingScope, NodeVisitor, VisitorFileCheck};
#[cfg(test)]
use crate::checks::rules::RustCoverage;
use crate::reports::findings::Finding;
use crate::syntax::{Language, ParsedFile};

const CHECK_ID: &str = "SAFE-3";
const PYTHON_KINDS: &[&str] = &["call"];
const CALL_EXPR_KINDS: &[&str] = &["call_expression"];

pub const CHECK: VisitorFileCheck = VisitorFileCheck {
    check: FileCheck {
        check_id: CHECK_ID,
        anchor: FindingScope::Line,
        title: "Missing External Deadlines",
        summary: concat!(
            "Known external calls without a timeout: Python requests, subprocess, urlopen, socket, smtplib, ",
            "aiohttp.ClientSession, openai/anthropic/mistralai clients, redis (socket_timeout), asyncpg ",
            "(timeout/command_timeout), and explicit timeout=None on httpx or HTTP client methods; server-side ",
            "JS/TS/JSX/TSX fetch without signal and axios without timeout; Rust reqwest/ureq clients, builder chains, ",
            "and one-shot requests without a timeout, and std/tokio TcpStream::connect without a deadline (including ",
            "imported aliases, respecting shadowing; tokio::time::timeout wrappers and test/support scopes are exempt)."
        ),
        languages: CheckLanguages::All,
        run: check_unbounded_calls,
    },
    visitor: NodeVisitor::Stateful {
        kinds: visitor_kinds,
        start: start_visitor,
    },
};

#[cfg(test)]
pub const RUST_COVERAGE: Option<RustCoverage> = Some(RustCoverage::production(
    "src/client.rs",
    "async fn fetch(url: &str) {\n    let _ = reqwest::get(url).await;\n}\n",
));

fn visitor_kinds(language: Language) -> &'static [&'static str] {
    match language {
        Language::Python => PYTHON_KINDS,
        language if language.is_script() => CALL_EXPR_KINDS,
        Language::Rust => CALL_EXPR_KINDS,
        _ => &[],
    }
}

fn may_call_unbounded(parsed: &ParsedFile) -> bool {
    match parsed.language {
        Language::Python => parsed.text.contains("import") || parsed.text.contains("timeout"),
        language if language.is_script() => parsed.text.contains("fetch") || parsed.text.contains("axios"),
        Language::Rust => {
            parsed.text.contains("reqwest") || parsed.text.contains("ureq") || parsed.text.contains("TcpStream")
        }
        _ => false,
    }
}

fn start_visitor<'a>(parsed: &'a ParsedFile) -> Option<Box<dyn FileVisitor<'a> + 'a>> {
    if !may_call_unbounded(parsed) {
        return None;
    }
    match parsed.language {
        Language::Python => python::start_python_visitor(parsed),
        language if language.is_script() => scripts::start_script_visitor(parsed),
        Language::Rust => rust::start_rust_visitor(parsed),
        _ => None,
    }
}

pub fn check_unbounded_calls(parsed: &ParsedFile) -> Vec<Finding> {
    CHECK.visitor.run(parsed)
}
