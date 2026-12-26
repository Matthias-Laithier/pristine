mod findings;

use std::collections::HashMap;

use tree_sitter::Node;

use crate::reports::findings::Finding;
use crate::syntax::calls::callee_of;
use crate::syntax::python_calls::{keyword_values, qualified_callee};
use crate::syntax::{ParsedFile, named_children};
use findings::{cookie_findings, extractall_finding, jwt_finding, tls_finding, weak_hash_finding};

const WEAK_HASH_CALLS: &[&str] = &["hashlib.md5", "hashlib.sha1"];
const TLS_CLIENTS: &[&str] = &["requests", "httpx", "aiohttp", "urllib3"];

#[derive(Clone, Copy)]
struct WebScope {
    jwt: bool,
    tls: bool,
    archive: bool,
    weak_hash: bool,
    cookie: bool,
    has_http: bool,
    has_archive: bool,
}

fn call_flags(callee: &str, qualified: &str, scope: WebScope) -> (bool, bool, bool, bool, bool) {
    let jwt = scope.jwt && (qualified.ends_with("jwt.decode") || callee.ends_with("jwt.decode"));
    let tls = scope.tls && (scope.has_http || TLS_CLIENTS.contains(&qualified.split('.').next().unwrap_or("")));
    let archive = scope.archive && scope.has_archive && callee.ends_with(".extractall");
    let weak_hash = scope.weak_hash && WEAK_HASH_CALLS.contains(&qualified);
    let cookie = scope.cookie && callee.ends_with(".set_cookie");
    (jwt, tls, archive, weak_hash, cookie)
}

fn call_web_findings(
    parsed: &ParsedFile,
    call: Node<'_>,
    callee: &str,
    qualified: &str,
    scope: WebScope,
    findings: &mut Vec<Finding>,
) {
    let (jwt, tls, archive, weak_hash, cookie) = call_flags(callee, qualified, scope);
    if !(jwt || tls || archive || weak_hash || cookie) {
        return;
    }
    let kws = call_kws(parsed, call);
    if jwt && let Some(found) = jwt_finding(parsed, call, qualified, &kws) {
        findings.push(found);
    }
    if tls && let Some(found) = tls_finding(parsed, call, qualified, &kws, scope.has_http) {
        findings.push(found);
    }
    if archive && let Some(found) = extractall_finding(parsed, call, &kws, scope.has_archive) {
        findings.push(found);
    }
    if weak_hash && let Some(found) = weak_hash_finding(parsed, call, qualified, &kws) {
        findings.push(found);
    }
    if cookie {
        cookie_findings(parsed, call, &kws, findings);
    }
}

fn scoped_bindings(parsed: &ParsedFile, bindings: &HashMap<String, String>) -> WebScope {
    let text = &parsed.text;
    WebScope {
        jwt: text.contains("jwt"),
        tls: text.contains("verify") || text.contains("ssl"),
        archive: text.contains("extractall"),
        weak_hash: text.contains("md5")
            || text.contains("sha1")
            || bindings.values().any(|value| WEAK_HASH_CALLS.contains(&value.as_str())),
        cookie: text.contains("set_cookie"),
        has_http: false,
        has_archive: false,
    }
}

fn transport_flags(scope: WebScope, bindings: &HashMap<String, String>) -> (bool, bool) {
    let (mut has_http, mut has_archive) = (false, false);
    for value in bindings.values() {
        let root = value.split('.').next().unwrap_or("");
        has_http |= scope.tls && TLS_CLIENTS.contains(&root);
        has_archive |= scope.archive && matches!(root, "tarfile" | "zipfile");
    }
    (has_http, has_archive)
}

pub(super) fn scan_python_web_security(
    parsed: &ParsedFile,
    bindings: &HashMap<String, String>,
    calls: &[Node<'_>],
    findings: &mut Vec<Finding>,
) {
    let scope = scoped_bindings(parsed, bindings);
    if !(scope.jwt || scope.tls || scope.archive || scope.weak_hash || scope.cookie) {
        return;
    }
    let (has_http, has_archive) = transport_flags(scope, bindings);
    let scope = WebScope {
        has_http,
        has_archive,
        ..scope
    };
    for &call in calls {
        let callee = callee_of(&parsed.text, call);
        let qualified = qualified_callee(&callee, bindings);
        let target = qualified.as_deref().unwrap_or(callee.as_ref());
        call_web_findings(parsed, call, callee.as_ref(), target, scope, findings);
    }
}

fn call_kws<'tree>(parsed: &ParsedFile, call: Node<'tree>) -> HashMap<String, Node<'tree>> {
    let Some(arguments) = call.child_by_field_name("arguments") else {
        return HashMap::new();
    };
    keyword_values(&parsed.text, &named_children(arguments))
}
