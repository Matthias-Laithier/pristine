use super::super::context::is_browser_client_file;
use super::super::context::{comparison_secret, script_random_context};
use super::super::secret_names::has_comparison_hint;
use super::super::{error_finding, warning_finding};
use super::tls;
use crate::checks::boundaries::data_flow::common::{extend_findings, regex_matches};
use crate::clients::literals::string_content;
use crate::reports::findings::Finding;
use crate::syntax::ParsedFile;
use crate::syntax::calls::callee_of;
use regex::Regex;
use std::sync::LazyLock;
use tree_sitter::Node;

const SCRIPT_EQ_OPS: &[&str] = &["===", "!==", "==", "!="];
const TRIVIAL_SCRIPT_KINDS: &[&str] = &["null", "undefined", "true", "false", "number"];
const COMPARE_FIX: &str = "use crypto.timingSafeEqual() for constant-time secret comparison";
const RANDOM_FIX: &str =
    "use crypto.randomBytes() or crypto.randomUUID() instead of Math.random() for security-sensitive values";
const MIN_LISTENER_ARGS: usize = 2;
const WEAK_HASH_ALGS: &[&str] = &["md5", "sha1"];
const STORAGE_SET_CALLEES: &[&str] = &[
    "localStorage.setItem",
    "sessionStorage.setItem",
    "window.localStorage.setItem",
    "window.sessionStorage.setItem",
];
const JWT_MSG: &str = "JWT configuration allows alg='none'; enforce a strict signature algorithm allowlist";
const WEAK_HASH_MSG: &str =
    "uses weak hash '{}' in security-sensitive context '{}'; use argon2/bcrypt/scrypt or SHA-256+";
const STORAGE_MSG: &str =
    "storing auth secret/token '{}' in Web Storage exposes it to XSS; use HttpOnly cookies instead";
const POSTMSG_MSG: &str =
    "window 'message' listener does not check event.origin; validate event.origin against an explicit allowlist";
static AUTH_STORAGE_KEY_RE: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(
        r"(?i)(?:^|[._-])(?:access_?token|refresh_?token|id_?token|auth_?token|jwt|bearer|api_?key|secret|session_?token)(?:$|[._-])",
    )
    .ok()
});
static JWT_NONE_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r#"(?i)algorithms\s*:\s*\[[^\]]*['"]none['"]"#).ok());

fn is_trivial_script_operand(parsed: &ParsedFile, node: Node<'_>) -> bool {
    if TRIVIAL_SCRIPT_KINDS.contains(&node.kind()) || node.kind() == "unary_expression" {
        return true;
    }
    if node.kind() == "identifier" {
        return parsed.node_text(node) == "undefined";
    }
    node.kind() == "string" && string_content(parsed, Some(node)).is_some_and(|content| content.is_empty())
}

fn comparison_finding(parsed: &ParsedFile, expression: Node<'_>) -> Option<Finding> {
    let operator = parsed.text_of(expression.child_by_field_name("operator")).unwrap_or("");
    if !SCRIPT_EQ_OPS.contains(&operator) {
        return None;
    }
    let left = expression.child_by_field_name("left")?;
    let right = expression.child_by_field_name("right")?;
    if is_trivial_script_operand(parsed, left) || is_trivial_script_operand(parsed, right) {
        return None;
    }
    let secret = comparison_secret(parsed, left, right, "member_expression", "property")?;
    Some(error_finding(
        parsed,
        expression,
        format!("non-constant-time comparison on '{secret}'; {COMPARE_FIX}"),
    ))
}

fn script_comparison_findings(parsed: &ParsedFile, binaries: &[Node<'_>], findings: &mut Vec<Finding>) {
    extend_findings(binaries.iter().copied(), findings, |expression| {
        comparison_finding(parsed, expression)
    });
}

fn script_random_findings(parsed: &ParsedFile, calls: &[Node<'_>], findings: &mut Vec<Finding>) {
    extend_findings(calls.iter().copied(), findings, |call| {
        if callee_of(&parsed.text, call) != "Math.random" {
            return None;
        }
        let context = script_random_context(parsed, call)?;
        let message = format!("uses Math.random() for '{context}'; {RANDOM_FIX}");
        Some(error_finding(parsed, call, message))
    });
}

pub(super) fn scan_script_crypto(
    parsed: &ParsedFile,
    binaries: &[Node<'_>],
    calls: &[Node<'_>],
    findings: &mut Vec<Finding>,
) {
    if (parsed.text.contains("==") || parsed.text.contains("!="))
        && has_comparison_hint(&parsed.text)
        && !is_browser_client_file(parsed)
    {
        script_comparison_findings(parsed, binaries, findings);
    }
    if parsed.text.contains("Math.random") {
        script_random_findings(parsed, calls, findings);
    }
}

fn storage_finding(parsed: &ParsedFile, call: Node<'_>, callee: &str, args: Option<Node<'_>>) -> Option<Finding> {
    if !STORAGE_SET_CALLEES.contains(&callee) {
        return None;
    }
    let args = args.filter(|args| args.named_child_count() > 0)?;
    let key = string_content(parsed, args.named_child(0))?;
    regex_matches(&AUTH_STORAGE_KEY_RE, &key).then(|| warning_finding(parsed, call, STORAGE_MSG.replace("{}", &key)))
}

fn message_listener_finding(
    parsed: &ParsedFile,
    call: Node<'_>,
    callee: &str,
    args: Option<Node<'_>>,
) -> Option<Finding> {
    if !callee.ends_with("addEventListener") {
        return None;
    }
    let args = args.filter(|args| args.named_child_count() >= MIN_LISTENER_ARGS)?;
    if string_content(parsed, args.named_child(0)).as_deref() != Some("message") {
        return None;
    }
    let handler = args.named_child(1)?;
    if !matches!(handler.kind(), "arrow_function" | "function_expression") {
        return None;
    }
    let body_text = parsed.text_of(Some(handler)).unwrap_or("");
    (!body_text.contains("origin")).then(|| warning_finding(parsed, call, POSTMSG_MSG))
}

fn create_hash_finding(parsed: &ParsedFile, call: Node<'_>, callee: &str, args: Option<Node<'_>>) -> Option<Finding> {
    if !callee.ends_with("createHash") {
        return None;
    }
    let args = args.filter(|args| args.named_child_count() > 0)?;
    let algorithm = string_content(parsed, args.named_child(0))
        .unwrap_or_default()
        .to_lowercase();
    if !WEAK_HASH_ALGS.contains(&algorithm.as_str()) {
        return None;
    }
    let context = script_random_context(parsed, call)?;
    Some(error_finding(
        parsed,
        call,
        WEAK_HASH_MSG.replacen("{}", &algorithm, 1).replacen("{}", &context, 1),
    ))
}

fn script_call_findings(
    parsed: &ParsedFile,
    call: Node<'_>,
    flags: (bool, bool, bool, bool),
    findings: &mut Vec<Finding>,
) {
    let (storage, listener, hash, algorithms) = flags;
    let callee = callee_of(&parsed.text, call);
    let args = call.child_by_field_name("arguments");
    if algorithms
        && parsed
            .text_of(args)
            .is_some_and(|text| text.contains("algorithms") && regex_matches(&JWT_NONE_RE, text))
    {
        findings.push(error_finding(parsed, call, JWT_MSG));
    }
    if storage && let Some(found) = storage_finding(parsed, call, &callee, args) {
        findings.push(found);
    }
    if listener && let Some(found) = message_listener_finding(parsed, call, &callee, args) {
        findings.push(found);
    }
    if hash && let Some(found) = create_hash_finding(parsed, call, &callee, args) {
        findings.push(found);
    }
}

pub(super) fn scan_script_web_security(parsed: &ParsedFile, calls: &[Node<'_>], findings: &mut Vec<Finding>) {
    let text = &parsed.text;
    tls::tls_findings(parsed, findings);
    let flags = (
        text.contains("Storage.setItem"),
        text.contains("addEventListener"),
        text.contains("createHash"),
        text.contains("algorithms"),
    );
    if !(flags.0 || flags.1 || flags.2 || flags.3) {
        return;
    }
    for &call in calls {
        script_call_findings(parsed, call, flags, findings);
    }
}
