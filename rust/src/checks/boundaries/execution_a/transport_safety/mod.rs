mod resource_calls;
mod resources;

use tree_sitter::Node;

use crate::checks::definitions::{CheckLanguages, FileCheck};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::{Language, ParsedFile, line_of, named_children};

const CHECK_ID: &str = "SAFE-19";
const TLS_FIX: &str = "keep TLS certificate verification enabled and configure trusted CA certificates instead";
const RESOURCE_TOKENS: &[&str] = &["open(", "NamedTemporaryFile", "Popen", ".acquire("];

pub const CHECK: FileCheck = FileCheck {
    check_id: CHECK_ID,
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
};

fn may_violate_transport_safety(parsed: &ParsedFile) -> bool {
    if parsed.is_test {
        return false;
    }
    if parsed.language == Language::Rust {
        return parsed.has_kind("call_expression") && parsed.text.contains("danger_accept_invalid_");
    }
    if parsed.language.is_script() {
        return parsed.text.contains("rejectUnauthorized") && parsed.text.contains("false");
    }
    if parsed.language != Language::Python {
        return false;
    }
    (parsed.text.contains("False") && (parsed.text.contains("verify") || parsed.text.contains("ssl")))
        || (parsed.text.contains("httpx") && parsed.text.contains("Client"))
        || (parsed.text.contains("aiohttp") && parsed.text.contains("ClientSession"))
        || RESOURCE_TOKENS.iter().any(|token| parsed.text.contains(token))
}

fn script_transport_findings(parsed: &ParsedFile) -> Vec<Finding> {
    let message = format!("disables TLS certificate verification ('rejectUnauthorized: false'); {TLS_FIX}");
    parsed
        .nodes_of(&["pair"])
        .into_iter()
        .filter(|pair| {
            super::common::text(parsed, pair.child_by_field_name("key")).trim_matches(['\'', '"'])
                == "rejectUnauthorized"
                && pair
                    .child_by_field_name("value")
                    .is_some_and(|value| value.kind() == "false")
        })
        .map(|pair| super::common::check_finding!(parsed, line_of(pair), Severity::Error, message.clone()))
        .collect()
}

fn rust_tls_finding(parsed: &ParsedFile, call: Node<'_>) -> Option<Finding> {
    if super::common::rust_test_scope(parsed, call) {
        return None;
    }
    let function = call
        .child_by_field_name("function")
        .filter(|function| function.kind() == "field_expression")?;
    let method = super::common::text(parsed, function.child_by_field_name("field"));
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
    Some(super::common::check_finding!(
        parsed,
        line,
        Severity::Error,
        format!("disables TLS verification ('.{method}(true)'); {TLS_FIX}"),
    ))
}

fn rust_tls_findings(parsed: &ParsedFile) -> Vec<Finding> {
    let mut findings: Vec<Finding> = parsed
        .nodes_of(&["call_expression"])
        .into_iter()
        .filter_map(|call| rust_tls_finding(parsed, call))
        .collect();
    findings.sort_by_key(|finding| finding.line);
    findings
}

pub fn check_transport_safety(parsed: &ParsedFile) -> Vec<Finding> {
    if !may_violate_transport_safety(parsed) {
        return Vec::new();
    }
    if parsed.language == Language::Rust {
        return rust_tls_findings(parsed);
    }
    if parsed.language.is_script() {
        return script_transport_findings(parsed);
    }
    if parsed.language != Language::Python {
        return Vec::new();
    }
    let bindings = super::common::python_bindings(parsed);
    let mut findings =
        if parsed.text.contains("False") && (parsed.text.contains("verify") || parsed.text.contains("ssl")) {
            resources::python_tls_findings(parsed, &bindings)
        } else {
            Vec::new()
        };
    findings.extend(resources::python_managed_findings(parsed, &bindings));
    findings
}
