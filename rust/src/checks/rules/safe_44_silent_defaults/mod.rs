mod fallbacks;
mod operations;
#[cfg(test)]
mod tests;

use tree_sitter::Node;

use crate::checks::core::rust_quality::{is_exempt_rust_file, is_in_test, method_call_parts, sort_and_dedup};
use crate::checks::definitions::{CheckLanguages, FileCheck, FileVisitor, FindingScope, NodeVisitor, VisitorFileCheck};
#[cfg(test)]
use crate::checks::rules::RustCoverage;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::{Language, ParsedFile, line_of};
use fallbacks::{is_silent_err_arm, silent_sink_label};
use operations::{fallible_operation_name, peel_ok_and_await};

const CHECK_ID: &str = "SAFE-44";
const VISITOR_KINDS: &[&str] = &["call_expression", "match_expression"];

pub const CHECK: VisitorFileCheck = VisitorFileCheck {
    check: FileCheck {
        check_id: CHECK_ID,
        anchor: FindingScope::Line,
        title: "Fallible Operations Silently Defaulted",
        summary: concat!(
            "Known fallible Rust operations (filesystem/IO, deserialization, `.parse()`, UTF-8, `try_from`/`try_into`, ",
            "locks, `Command::output`/`status`) whose `Result` error is silently replaced with a default or fallback ",
            "via `.unwrap_or_default()`, `.unwrap_or(...)`, `.unwrap_or_else(|_| <default>)`, `.ok().unwrap_or*()`, or ",
            "an unguarded/unlogged `Err(_)` match arm returning a default/literal (warning). `Option` lookups, ",
            "serialization (`to_*`), `env::var`/`canonicalize`/`duration_since`, lossless best-effort fallbacks ",
            "preserving the original input, explicit boolean fallbacks, guarded `Err(_) if ...`, recovery calls/control flow, ",
            "logged errors, and test scopes are exempt."
        ),
        languages: CheckLanguages::RustOnly,
        run: check_silent_defaults,
    },
    visitor: NodeVisitor::Stateful {
        kinds: visitor_kinds,
        start: start_visitor,
    },
};

#[cfg(test)]
pub const RUST_COVERAGE: Option<RustCoverage> = Some(RustCoverage::production(
    "src/defaults.rs",
    "fn load_cfg() -> String {\n    std::fs::read_to_string(\"cfg.toml\").unwrap_or_default()\n}\n",
));

fn visitor_kinds(language: Language) -> &'static [&'static str] {
    if language == Language::Rust { VISITOR_KINDS } else { &[] }
}

struct SilentDefaultsVisitor {
    has_unwrap_or: bool,
    has_err: bool,
    findings: Vec<Finding>,
}

impl<'a> FileVisitor<'a> for SilentDefaultsVisitor {
    fn visit(&mut self, parsed: &'a ParsedFile, node: Node<'a>) {
        let hit = match node.kind() {
            "call_expression" if self.has_unwrap_or => call_finding(parsed, node),
            "match_expression" if self.has_err => match_finding(parsed, node),
            _ => None,
        };
        if let Some(finding) = hit {
            self.findings.push(finding);
        }
    }

    fn finish(mut self: Box<Self>, _parsed: &'a ParsedFile, out: &mut Vec<Finding>) {
        sort_and_dedup(&mut self.findings);
        out.extend(self.findings);
    }
}

fn start_visitor<'a>(parsed: &'a ParsedFile) -> Option<Box<dyn FileVisitor<'a> + 'a>> {
    if is_exempt_rust_file(parsed) {
        return None;
    }
    let has_unwrap_or = parsed.text.contains("unwrap_or");
    let has_err = parsed.text.contains("Err");
    if !has_unwrap_or && !has_err {
        return None;
    }
    Some(Box::new(SilentDefaultsVisitor {
        has_unwrap_or,
        has_err,
        findings: Vec::new(),
    }))
}

fn check_silent_defaults(parsed: &ParsedFile) -> Vec<Finding> {
    CHECK.visitor.run(parsed)
}

fn call_finding(parsed: &ParsedFile, call: Node<'_>) -> Option<Finding> {
    let (receiver, sink, args, _) = method_call_parts(parsed, call)?;
    if !matches!(sink, "unwrap_or_default" | "unwrap_or" | "unwrap_or_else") {
        return None;
    }
    let target = peel_ok_and_await(parsed, receiver);
    let op = fallible_operation_name(parsed, target)?;
    let sink_label = silent_sink_label(parsed, sink, args, target)?;
    if is_in_test(parsed, call) {
        return None;
    }
    let message = format!(
        "fallible `{op}` error is silently replaced with a fallback via `{sink_label}`; propagate with `?` or log/handle the error explicitly"
    );
    Some(Finding::code(
        parsed.path.clone(),
        line_of(call),
        CHECK_ID,
        Severity::Warning,
        message,
    ))
}

fn match_finding(parsed: &ParsedFile, node: Node<'_>) -> Option<Finding> {
    let value = peel_ok_and_await(parsed, node.child_by_field_name("value")?);
    let op = fallible_operation_name(parsed, value)?;
    let body = node.child_by_field_name("body")?;
    let mut cursor = body.walk();
    let has_silent_err = body
        .named_children(&mut cursor)
        .filter(|child| child.kind() == "match_arm")
        .any(|arm| is_silent_err_arm(parsed, arm));
    if !has_silent_err || is_in_test(parsed, node) {
        return None;
    }
    let message = format!(
        "fallible `{op}` error is silently replaced with a fallback via `Err(_)` match arm; propagate with `?` or log/handle the error explicitly"
    );
    Some(Finding::code(
        parsed.path.clone(),
        line_of(node),
        CHECK_ID,
        Severity::Warning,
        message,
    ))
}
