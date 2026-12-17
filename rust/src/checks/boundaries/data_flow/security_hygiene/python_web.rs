//! SAFE-38 Python web security: JWT, TLS, archive extraction, weak hashes, cookies.

use std::collections::HashMap;
use std::sync::LazyLock;

use regex::Regex;
use tree_sitter::Node;

use super::patterns::{error_finding, is_random_secret_context, warning_finding};
use crate::reports::findings::Finding;
use crate::syntax::calls::callee_of;
use crate::syntax::python_calls::{keyword_values, qualified_callee};
use crate::syntax::{ParsedFile, named_children};

const WEAK_HASH_CALLS: &[&str] = &["hashlib.md5", "hashlib.sha1"];
const TLS_CLIENTS: &[&str] = &["requests", "httpx", "aiohttp", "urllib3"];
const JWT_MSG: &str =
    "JWT decode disables signature verification or allows alg='none'; verify signatures with an explicit allowlist";
const TLS_MSG: &str = "HTTP request disables TLS certificate verification ({}=False); keep TLS verification enabled";
const EXTRACTALL_MSG: &str = "archive .extractall() without filter='data' or member path validation is vulnerable to Zip/Tar Slip path traversal";
const WEAK_HASH_MSG: &str =
    "uses weak hash '{}()' in security-sensitive context '{}'; use argon2/bcrypt/scrypt or SHA-256+";
const COOKIE_MSG: &str = "set_cookie() explicitly sets {}=False; keep auth/session cookies Secure and HttpOnly";

static JWT_NONE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?i)['"]none['"]"#).expect("valid jwt none regex"));
static JWT_VERIFY_FALSE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"['"]verify_signature['"]\s*:\s*False"#).expect("valid jwt verify regex"));

fn call_kws<'tree>(parsed: &ParsedFile, call: Node<'tree>) -> HashMap<String, Node<'tree>> {
    let Some(arguments) = call.child_by_field_name("arguments") else {
        return HashMap::new();
    };
    keyword_values(&parsed.text, &named_children(arguments))
}

fn hash_context(parsed: &ParsedFile, call: Node<'_>) -> Option<String> {
    let mut parent = call.parent();
    while let Some(current) = parent {
        if current.kind() == "function_definition" {
            let name = parsed.function_name(current).to_string();
            return is_random_secret_context(&name).then_some(name);
        }
        if current.kind() == "assignment" {
            let target = parsed
                .text_of(current.child_by_field_name("left"))
                .unwrap_or("")
                .rsplit('.')
                .next()
                .unwrap_or("");
            if !target.is_empty() && is_random_secret_context(target) {
                return Some(target.to_string());
            }
        }
        parent = current.parent();
    }
    None
}

fn jwt_finding(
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
    let bad = kws.get("verify").is_some_and(|verify| verify.kind() == "false")
        || JWT_VERIFY_FALSE_RE.is_match(opts_text)
        || JWT_NONE_RE.is_match(algs_text);
    bad.then(|| error_finding(parsed, call, JWT_MSG))
}

fn tls_finding(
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
    for key in ["verify", "ssl"] {
        if kws.get(key).is_some_and(|value| value.kind() == "false") {
            return Some(error_finding(parsed, call, TLS_MSG.replace("{}", key)));
        }
    }
    None
}

fn extractall_finding(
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

fn weak_hash_finding(
    parsed: &ParsedFile,
    call: Node<'_>,
    qualified: &str,
    kws: &HashMap<String, Node<'_>>,
) -> Option<Finding> {
    if !WEAK_HASH_CALLS.contains(&qualified) {
        return None;
    }
    if kws.get("usedforsecurity").is_some_and(|value| value.kind() == "false") {
        return None;
    }
    let context = hash_context(parsed, call)?;
    Some(error_finding(
        parsed,
        call,
        WEAK_HASH_MSG.replacen("{}", qualified, 1).replacen("{}", &context, 1),
    ))
}

fn cookie_findings(parsed: &ParsedFile, call: Node<'_>, kws: &HashMap<String, Node<'_>>, findings: &mut Vec<Finding>) {
    let callee = callee_of(&parsed.text, call);
    if !callee.ends_with(".set_cookie") {
        return;
    }
    for key in ["httponly", "secure"] {
        if kws.get(key).is_some_and(|value| value.kind() == "false") {
            findings.push(warning_finding(parsed, call, COOKIE_MSG.replace("{}", key)));
        }
    }
}

fn call_web_findings(
    parsed: &ParsedFile,
    call: Node<'_>,
    bindings: &HashMap<String, String>,
    has_http: bool,
    has_archive: bool,
    findings: &mut Vec<Finding>,
) {
    let callee = callee_of(&parsed.text, call);
    let qualified = qualified_callee(&callee, bindings).unwrap_or_else(|| callee.to_string());
    let kws = call_kws(parsed, call);
    if let Some(found) = jwt_finding(parsed, call, &qualified, &kws) {
        findings.push(found);
    }
    if let Some(found) = tls_finding(parsed, call, &qualified, &kws, has_http) {
        findings.push(found);
    }
    if let Some(found) = extractall_finding(parsed, call, &kws, has_archive) {
        findings.push(found);
    }
    if let Some(found) = weak_hash_finding(parsed, call, &qualified, &kws) {
        findings.push(found);
    }
    cookie_findings(parsed, call, &kws, findings);
}

pub fn scan_python_web_security(parsed: &ParsedFile, bindings: &HashMap<String, String>, findings: &mut Vec<Finding>) {
    let text = &parsed.text;
    if !["jwt", "verify=", "ssl=", "extractall", "md5", "sha1", "set_cookie"]
        .iter()
        .any(|token| text.contains(token))
    {
        return;
    }
    let roots: Vec<&str> = bindings
        .values()
        .map(|value| value.split('.').next().unwrap_or(""))
        .collect();
    let has_http = roots.iter().any(|root| TLS_CLIENTS.contains(root));
    let has_archive = roots.iter().any(|root| matches!(*root, "tarfile" | "zipfile"));
    for call in parsed.nodes_of(&["call"]) {
        call_web_findings(parsed, call, bindings, has_http, has_archive, findings);
    }
}
