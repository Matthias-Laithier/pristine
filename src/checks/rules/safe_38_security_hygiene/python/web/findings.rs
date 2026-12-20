use std::collections::HashMap;
use std::sync::LazyLock;

use regex::Regex;
use tree_sitter::Node;

use super::super::super::context::python_random_context;
use super::super::super::{error_finding, warning_finding};
use super::{TLS_CLIENTS, WEAK_HASH_CALLS};
use crate::checks::boundaries::data_flow::common::regex_matches;
use crate::reports::findings::Finding;
use crate::syntax::ParsedFile;
use crate::syntax::calls::callee_of;

const JWT_MSG: &str =
    "JWT decode disables signature verification or allows alg='none'; verify signatures with an explicit allowlist";
const TLS_MSG: &str = "HTTP request disables TLS certificate verification ({}=False); keep TLS verification enabled";
const EXTRACTALL_MSG: &str = "archive .extractall() without filter='data' or member path validation is vulnerable to Zip/Tar Slip path traversal";
const WEAK_HASH_MSG: &str =
    "uses weak hash '{}()' in security-sensitive context '{}'; use argon2/bcrypt/scrypt or SHA-256+";
const COOKIE_MSG: &str = "set_cookie() explicitly sets {}=False; keep auth/session cookies Secure and HttpOnly";
const BOOLEAN_FALSE: &str = "false";

static JWT_NONE_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r#"(?i)['"]none['"]"#).ok());
static JWT_VERIFY_FALSE_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r#"['"]verify_signature['"]\s*:\s*False"#).ok());

fn is_false_keyword(kws: &HashMap<String, Node<'_>>, key: &str) -> bool {
    kws.get(key).is_some_and(|value| value.kind() == BOOLEAN_FALSE)
}

pub(super) fn jwt_finding(
    parsed: &ParsedFile,
    call: Node<'_>,
    qualified: &str,
    kws: &HashMap<String, Node<'_>>,
) -> Option<Finding> {
    let callee = callee_of(&parsed.text, call);
    if !qualified.ends_with("jwt.decode") && !callee.ends_with("jwt.decode") {
        return None;
    }
    let opts_text = parsed.text_of(kws.get("options").copied()).unwrap_or("");
    let algs_text = parsed.text_of(kws.get("algorithms").copied()).unwrap_or("");
    let bad = is_false_keyword(kws, "verify")
        || regex_matches(&JWT_VERIFY_FALSE_RE, opts_text)
        || regex_matches(&JWT_NONE_RE, algs_text);
    bad.then(|| error_finding(parsed, call, JWT_MSG))
}

pub(super) fn tls_finding(
    parsed: &ParsedFile,
    call: Node<'_>,
    qualified: &str,
    kws: &HashMap<String, Node<'_>>,
    has_http: bool,
) -> Option<Finding> {
    let root = qualified.split('.').next().unwrap_or("");
    if !has_http && !TLS_CLIENTS.contains(&root) {
        return None;
    }
    ["verify", "ssl"]
        .into_iter()
        .find(|key| is_false_keyword(kws, key))
        .map(|key| error_finding(parsed, call, TLS_MSG.replace("{}", key)))
}

pub(super) fn extractall_finding(
    parsed: &ParsedFile,
    call: Node<'_>,
    kws: &HashMap<String, Node<'_>>,
    has_archive: bool,
) -> Option<Finding> {
    let callee = callee_of(&parsed.text, call);
    if !has_archive || !callee.ends_with(".extractall") || kws.contains_key("filter") {
        return None;
    }
    Some(error_finding(parsed, call, EXTRACTALL_MSG))
}

pub(super) fn weak_hash_finding(
    parsed: &ParsedFile,
    call: Node<'_>,
    qualified: &str,
    kws: &HashMap<String, Node<'_>>,
) -> Option<Finding> {
    if !WEAK_HASH_CALLS.contains(&qualified) || is_false_keyword(kws, "usedforsecurity") {
        return None;
    }
    let context = python_random_context(parsed, call)?;
    Some(error_finding(
        parsed,
        call,
        WEAK_HASH_MSG.replacen("{}", qualified, 1).replacen("{}", &context, 1),
    ))
}

pub(super) fn cookie_findings(
    parsed: &ParsedFile,
    call: Node<'_>,
    kws: &HashMap<String, Node<'_>>,
    findings: &mut Vec<Finding>,
) {
    let callee = callee_of(&parsed.text, call);
    if !callee.ends_with(".set_cookie") {
        return;
    }
    for key in ["httponly", "secure"] {
        if is_false_keyword(kws, key) {
            findings.push(warning_finding(parsed, call, COOKIE_MSG.replace("{}", key)));
        }
    }
}
