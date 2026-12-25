mod names;
mod python;
mod rust;
mod script;

#[cfg(test)]
mod tests;

use std::sync::LazyLock;

use memchr::{memchr, memmem};
use regex::Regex;
use tree_sitter::Node;

use crate::checks::boundaries::data_flow::common::finding_at;
use crate::checks::definitions::{CheckLanguages, FileCheck, FindingScope, NodeVisitor, VisitorFileCheck};
#[cfg(test)]
use crate::checks::rules::RustCoverage;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::{Language, ParsedFile};

pub const CHECK_ID: &str = "SAFE-27";
pub const BASE_SECRET_WORDS: &[&str] = &[
    "password",
    "passwd",
    "secret",
    "api_key",
    "access_token",
    "refresh_token",
    "auth_token",
    "id_token",
    "private_key",
    "client_secret",
    "bearer_token",
    "signing_secret",
    "webhook_secret",
    "authorization",
];
pub(super) const LOG_FIX: &str = "redact or omit credentials and environment maps before logging";
const PY_LOG_RECEIVERS: &[&str] = &["logger", "log", "logging"];
const PY_LOG_METHODS: &[&str] = &[
    "debug",
    "info",
    "warning",
    "warn",
    "error",
    "exception",
    "critical",
    "log",
];
const SCRIPT_LOG_RECEIVERS: &[&str] = &["console", "logger", "log"];
const SCRIPT_LOG_METHODS: &[&str] = &["log", "info", "warn", "error", "debug"];
const PY_KINDS: &[&str] = &["call"];
const RUST_KINDS: &[&str] = &["macro_invocation"];
const SCRIPT_KINDS: &[&str] = &["call_expression"];

static SECRET_HINT: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(
        r"(?i)password|passwd|secret|authorization|(?:api|private)_?key|(?:access|refresh|auth|id|bearer)_?token",
    )
    .ok()
});

pub const CHECK: VisitorFileCheck = VisitorFileCheck {
    check: FileCheck {
        check_id: CHECK_ID,
        anchor: FindingScope::Line,
        title: "Sensitive Data in Logs",
        summary: "Logging full os.environ / process.env / std::env::vars() maps or secret-named identifiers, attributes, \
                  object properties, and method calls via Python logging/print, JS/TS console/logger, or Rust log/tracing \
                  macros. Redaction/boolean/len helpers and tests are exempt.",
        languages: CheckLanguages::All,
        run: check_secret_logging,
    },
    visitor: NodeVisitor::Stateless {
        kinds: visitor_kinds,
        prefilter: may_have_log_call,
        visit: visit_node,
    },
};

#[cfg(test)]
pub const RUST_COVERAGE: Option<RustCoverage> = Some(RustCoverage::production(
    "src/audit.rs",
    "fn audit(api_key: &str) {\n    tracing::info!(api_key = %api_key, \"authenticated\");\n}\n",
));

type LogMatcher = fn(&ParsedFile, Node<'_>) -> bool;
type Hint = fn(&str) -> bool;
type Detector = fn(&ParsedFile, Node<'_>) -> Option<String>;

fn visitor_kinds(language: Language) -> &'static [&'static str] {
    match language {
        Language::Python => PY_KINDS,
        Language::Rust => RUST_KINDS,
        _ if language.is_script() => SCRIPT_KINDS,
        _ => &[],
    }
}

fn may_have_log_call(parsed: &ParsedFile) -> bool {
    if parsed.is_test {
        return false;
    }
    let bytes = parsed.bytes();
    if parsed.language == Language::Python {
        return memchr(b'(', bytes).is_some()
            && (memmem::find(bytes, b"log").is_some() || memmem::find(bytes, b"print").is_some());
    }
    if parsed.language == Language::Rust {
        return memchr(b'!', bytes).is_some()
            && (memmem::find(bytes, b"log").is_some() || memmem::find(bytes, b"tracing").is_some());
    }
    parsed.language.is_script()
        && memchr(b'(', bytes).is_some()
        && (memmem::find(bytes, b"console").is_some() || memmem::find(bytes, b"log").is_some())
}

fn call_finding(
    parsed: &ParsedFile,
    call: Node<'_>,
    is_log: LogMatcher,
    hint: Hint,
    detect: Detector,
) -> Option<Finding> {
    if !is_log(parsed, call) {
        return None;
    }
    let arguments = call.child_by_field_name("arguments")?;
    if arguments.named_child_count() == 0 || !hint(parsed.text_of(Some(arguments)).unwrap_or("")) {
        return None;
    }
    let leaked = names::iter_arg_values(parsed, arguments)
        .into_iter()
        .find_map(|node| detect(parsed, node))?;
    Some(finding_at(
        parsed,
        call,
        CHECK_ID,
        Severity::Error,
        format!("logs sensitive value '{leaked}'; {LOG_FIX}"),
    ))
}

fn visit_node(parsed: &ParsedFile, node: Node<'_>, out: &mut Vec<Finding>) {
    let found = match parsed.language {
        Language::Python => call_finding(
            parsed,
            node,
            python::is_log_call,
            python::args_hint,
            python::node_secret,
        ),
        Language::Rust => rust::macro_finding(parsed, node),
        _ => call_finding(
            parsed,
            node,
            script::is_log_call,
            script::args_hint,
            script::node_secret,
        ),
    };
    if let Some(finding) = found {
        out.push(finding);
    }
}

fn check_secret_logging(parsed: &ParsedFile) -> Vec<Finding> {
    CHECK.visitor.run(parsed)
}
