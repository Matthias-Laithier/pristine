mod python;
mod python_calls;
mod scripts;

use crate::checks::definitions::{CheckLanguages, FileCheck};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::{Language, ParsedFile, line_of};

const CHECK_ID: &str = "SAFE-3";
const RUST_CALLS: &[&str] = &[
    "reqwest::Client::new",
    "reqwest::get",
    "reqwest::blocking::get",
    "reqwest::blocking::Client::new",
];
const RUST_FIX: &str = "use reqwest::Client::builder().timeout(...) and reuse the configured client";

pub const CHECK: FileCheck = FileCheck {
    check_id: CHECK_ID,
    title: "Missing External Deadlines",
    summary: concat!(
        "Known external calls without a timeout: Python requests, subprocess, urlopen, socket, smtplib, ",
        "aiohttp.ClientSession, openai/anthropic/mistralai clients, redis (socket_timeout), asyncpg ",
        "(timeout/command_timeout), and explicit timeout=None on httpx or HTTP client methods; server-side ",
        "JS/TS/JSX/TSX fetch without signal and axios without timeout; Rust reqwest clients and one-shot requests ",
        "without an explicit client timeout."
    ),
    languages: CheckLanguages::All,
    run: check_unbounded_calls,
};

fn may_call_unbounded(parsed: &ParsedFile) -> bool {
    match parsed.language {
        Language::Python => {
            parsed.has_kind("call")
                && (parsed.has_kind("import_statement")
                    || parsed.has_kind("import_from_statement")
                    || parsed.text.contains("timeout"))
        }
        language if language.is_script() => {
            parsed.has_kind("call_expression") && (parsed.text.contains("fetch") || parsed.text.contains("axios"))
        }
        Language::Rust => parsed.has_kind("call_expression") && parsed.text.contains("reqwest"),
        _ => false,
    }
}

fn scan_rust(parsed: &ParsedFile) -> Vec<Finding> {
    parsed
        .nodes_of(&["call_expression"])
        .into_iter()
        .filter(|call| !super::common::rust_test_scope(parsed, *call))
        .filter_map(|call| {
            let callee = super::common::compact(parsed, call.child_by_field_name("function"));
            RUST_CALLS.contains(&callee.trim_start_matches("::")).then(|| {
                super::common::check_finding!(
                    parsed,
                    line_of(call),
                    Severity::Error,
                    format!("'{callee}' runs without a timeout or deadline; {RUST_FIX}"),
                )
            })
        })
        .collect()
}

pub fn check_unbounded_calls(parsed: &ParsedFile) -> Vec<Finding> {
    if !may_call_unbounded(parsed) {
        return Vec::new();
    }
    match parsed.language {
        Language::Python => python::scan_python(parsed),
        language if language.is_script() => scripts::scan_script(parsed),
        Language::Rust => scan_rust(parsed),
        _ => Vec::new(),
    }
}
