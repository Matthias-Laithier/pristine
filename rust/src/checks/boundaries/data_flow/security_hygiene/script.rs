//! SAFE-38 JS/TS security hygiene: fallbacks, exception exposure, timing,
//! randomness, path traversal, TLS, storage, and weak hashing.

use std::collections::HashSet;
use std::sync::LazyLock;

use regex::Regex;
use tree_sitter::Node;

use super::patterns::{
    error_finding, is_browser_client_file, is_comparison_secret_name, is_random_secret_context,
    is_rotation_compare_name, is_secret_env_key, warning_finding,
};
use crate::clients::literals::string_content;
use crate::reports::findings::Finding;
use crate::syntax::calls::callee_of;
use crate::syntax::parsing::{compact_text, owned_nodes, subtree_nodes};
use crate::syntax::{FUNCTION_KINDS, ParsedFile, line_of, named_children};

const SCRIPT_EQ_OPS: &[&str] = &["===", "!==", "==", "!="];
const TRIVIAL_SCRIPT_KINDS: &[&str] = &["null", "undefined", "true", "false", "number"];
const COMPARE_FIX: &str = "use crypto.timingSafeEqual() for constant-time secret comparison";
const RANDOM_FIX: &str =
    "use crypto.randomBytes() or crypto.randomUUID() instead of Math.random() for security-sensitive values";
const FALLBACK_OPS: &[&str] = &["||", "??"];
const HTTP_5XX_MIN: i64 = 500;
const HTTP_5XX_MAX: i64 = 599;
const MIN_TWO_ARGS: usize = 2;
const EXPRESS_SEND_METHODS: &[&str] = &["json", "send"];
const EXPRESS_STATUS_METHODS: &[&str] = &["status", "code"];
const EXPRESS_RECEIVERS: &[&str] = &["res", "response", "reply"];
const HONO_RECEIVERS: &[&str] = &["c", "ctx"];
const HONO_METHODS: &[&str] = &["json", "text"];
const WEB_RESPONSE_CALLEES: &[&str] = &["NextResponse.json", "Response.json"];
const FALLBACK_FIX: &str = "require the secret from the environment or secret manager without a hardcoded fallback";
const ERROR_EXPOSURE_FIX: &str = "return a generic error message and log full exception details server-side";
const ROUTE_PARAM_OBJECTS: &[&str] = &["req.params", "req.query", "request.params", "request.query", "params"];
const ROUTE_PARAM_CALLS: &[&str] = &["c.req.param", "c.req.query", "ctx.req.param", "ctx.req.query"];
const PATH_MODULE_SPECIFIERS: &[&str] = &["path", "node:path"];
const PATH_JOIN_METHODS: &[&str] = &["join", "resolve"];
const TRAVERSAL_FIX: &str =
    "resolve the path and verify containment with startsWith(), path.relative(), or path.isAbsolute()";
const STORAGE_SET_CALLEES: &[&str] = &[
    "localStorage.setItem",
    "sessionStorage.setItem",
    "window.localStorage.setItem",
    "window.sessionStorage.setItem",
];
const MIN_LISTENER_ARGS: usize = 2;
const WEAK_HASH_ALGS: &[&str] = &["md5", "sha1"];
const TLS_MSG: &str = "disables TLS certificate verification ({}); keep TLS verification enabled";
const JWT_MSG: &str = "JWT configuration allows alg='none'; enforce a strict signature algorithm allowlist";
const WEAK_HASH_MSG: &str =
    "uses weak hash '{}' in security-sensitive context '{}'; use argon2/bcrypt/scrypt or SHA-256+";
const STORAGE_MSG: &str =
    "storing auth secret/token '{}' in Web Storage exposes it to XSS; use HttpOnly cookies instead";
const POSTMSG_MSG: &str =
    "window 'message' listener does not check event.origin; validate event.origin against an explicit allowlist";
const COOKIE_MSG: &str =
    "cookie options explicitly disable '{}' (false); keep auth/session cookies httpOnly and secure";

static AUTH_STORAGE_KEY_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)(?:^|[._-])(?:access_?token|refresh_?token|id_?token|auth_?token|jwt|bearer|api_?key|secret|session_?token)(?:$|[._-])",
    )
    .expect("valid auth storage key regex")
});
static JWT_NONE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?i)algorithms\s*:\s*\[[^\]]*['"]none['"]"#).expect("valid script jwt none regex"));

fn script_leaf_name(parsed: &ParsedFile, node: Node<'_>) -> String {
    if node.kind() == "identifier" {
        return parsed.node_text(node).to_string();
    }
    if node.kind() == "member_expression" {
        return parsed
            .text_of(node.child_by_field_name("property"))
            .unwrap_or("")
            .to_string();
    }
    String::new()
}

fn script_secret_operand(parsed: &ParsedFile, node: Node<'_>) -> Option<String> {
    let leaf = script_leaf_name(parsed, node);
    if leaf.is_empty() || !is_comparison_secret_name(&leaf) {
        return None;
    }
    if node.kind() == "member_expression" {
        Some(parsed.node_text(node).to_string())
    } else {
        Some(leaf)
    }
}

fn is_trivial_script_operand(parsed: &ParsedFile, node: Node<'_>) -> bool {
    if TRIVIAL_SCRIPT_KINDS.contains(&node.kind()) || node.kind() == "unary_expression" {
        return true;
    }
    if node.kind() == "identifier" {
        return parsed.node_text(node) == "undefined";
    }
    node.kind() == "string" && string_content(parsed, Some(node)).is_some_and(|content| content.is_empty())
}

fn script_comparison_findings(parsed: &ParsedFile, findings: &mut Vec<Finding>) {
    for expression in parsed.nodes_of(&["binary_expression"]) {
        if !SCRIPT_EQ_OPS.contains(&parsed.text_of(expression.child_by_field_name("operator")).unwrap_or("")) {
            continue;
        }
        let (Some(left), Some(right)) = (
            expression.child_by_field_name("left"),
            expression.child_by_field_name("right"),
        ) else {
            continue;
        };
        if is_trivial_script_operand(parsed, left) || is_trivial_script_operand(parsed, right) {
            continue;
        }
        if is_rotation_compare_name(&script_leaf_name(parsed, left))
            || is_rotation_compare_name(&script_leaf_name(parsed, right))
        {
            continue;
        }
        if let Some(secret) = script_secret_operand(parsed, left).or_else(|| script_secret_operand(parsed, right)) {
            findings.push(error_finding(
                parsed,
                expression,
                format!("non-constant-time comparison on '{secret}'; {COMPARE_FIX}"),
            ));
        }
    }
}

fn script_context_name(parsed: &ParsedFile, function: Node<'_>) -> String {
    parsed
        .script_function_name(function)
        .unwrap_or_else(|| parsed.function_name(function))
        .to_string()
}

fn script_random_context(parsed: &ParsedFile, call: Node<'_>) -> Option<String> {
    let mut parent = call.parent();
    while let Some(current) = parent {
        if FUNCTION_KINDS.contains(&current.kind()) {
            let name = script_context_name(parsed, current);
            return is_random_secret_context(&name).then_some(name);
        }
        let field = if current.kind() == "variable_declarator" {
            "name"
        } else if current.kind() == "assignment_expression" {
            "left"
        } else {
            ""
        };
        if !field.is_empty() {
            let target = parsed
                .text_of(current.child_by_field_name(field))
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

fn script_random_findings(parsed: &ParsedFile, findings: &mut Vec<Finding>) {
    for call in parsed.nodes_of(&["call_expression"]) {
        if callee_of(&parsed.text, call) != "Math.random" {
            continue;
        }
        if let Some(context) = script_random_context(parsed, call) {
            findings.push(error_finding(
                parsed,
                call,
                format!("uses Math.random() for '{context}'; {RANDOM_FIX}"),
            ));
        }
    }
}

fn scan_script_crypto(parsed: &ParsedFile, findings: &mut Vec<Finding>) {
    if !is_browser_client_file(parsed) {
        script_comparison_findings(parsed, findings);
    }
    if parsed.text.contains("Math.random") {
        script_random_findings(parsed, findings);
    }
}

fn non_empty_script_string(parsed: &ParsedFile, node: Option<Node<'_>>) -> Option<String> {
    let node = node?;
    if node.kind() == "string" {
        return string_content(parsed, Some(node)).filter(|content| !content.is_empty());
    }
    if node.kind() == "template_string"
        && !named_children(node)
            .iter()
            .any(|child| child.kind() == "template_substitution")
    {
        let content = parsed.node_text(node).trim_matches('`');
        return (!content.is_empty()).then(|| content.to_string());
    }
    None
}

fn process_env_key(parsed: &ParsedFile, node: Option<Node<'_>>) -> Option<String> {
    let node = node?;
    if compact_text(&parsed.text, node.child_by_field_name("object")).as_ref() != "process.env" {
        return None;
    }
    if node.kind() == "member_expression" {
        return parsed.text_of(node.child_by_field_name("property")).map(str::to_string);
    }
    if node.kind() == "subscript_expression" {
        return string_content(parsed, node.child_by_field_name("index"));
    }
    None
}

fn script_env_fallback_findings(parsed: &ParsedFile, findings: &mut Vec<Finding>) {
    for expression in parsed.nodes_of(&["binary_expression"]) {
        if !FALLBACK_OPS.contains(&parsed.text_of(expression.child_by_field_name("operator")).unwrap_or("")) {
            continue;
        }
        let Some(key) = process_env_key(parsed, expression.child_by_field_name("left")) else {
            continue;
        };
        if is_secret_env_key(&key) && non_empty_script_string(parsed, expression.child_by_field_name("right")).is_some()
        {
            findings.push(error_finding(
                parsed,
                expression,
                format!("hardcoded fallback default for secret '{key}'; {FALLBACK_FIX}"),
            ));
        }
    }
}

fn int_literal(parsed: &ParsedFile, node: Option<Node<'_>>) -> Option<i64> {
    let node = node.filter(|node| node.kind() == "number")?;
    let raw = parsed.node_text(node);
    raw.parse::<i64>().ok()
}

fn status_from_options_obj(parsed: &ParsedFile, node: Option<Node<'_>>) -> Option<i64> {
    let node = node.filter(|node| node.kind() == "object")?;
    for pair in named_children(node) {
        if pair.kind() == "pair" && parsed.text_of(pair.child_by_field_name("key")) == Some("status") {
            return int_literal(parsed, pair.child_by_field_name("value"));
        }
    }
    None
}

fn express_response_status(parsed: &ParsedFile, call: Node<'_>) -> (bool, Option<i64>) {
    let Some(function) = call
        .child_by_field_name("function")
        .filter(|fun| fun.kind() == "member_expression")
    else {
        return (false, None);
    };
    if !EXPRESS_SEND_METHODS.contains(&parsed.text_of(function.child_by_field_name("property")).unwrap_or("")) {
        return (false, None);
    }
    let Some(object) = function.child_by_field_name("object") else {
        return (false, None);
    };
    if object.kind() == "identifier" && EXPRESS_RECEIVERS.contains(&parsed.node_text(object)) {
        return (true, None);
    }
    let inner_function = object
        .child_by_field_name("function")
        .filter(|inner| inner.kind() == "member_expression");
    let Some(inner_function) = inner_function else {
        return (false, None);
    };
    let inner_method = parsed
        .text_of(inner_function.child_by_field_name("property"))
        .unwrap_or("");
    let inner_object = compact_text(&parsed.text, inner_function.child_by_field_name("object"))
        .rsplit('.')
        .next()
        .unwrap_or("")
        .to_string();
    if !EXPRESS_STATUS_METHODS.contains(&inner_method) || !EXPRESS_RECEIVERS.contains(&inner_object.as_str()) {
        return (false, None);
    }
    let args = object.child_by_field_name("arguments");
    let status = args
        .filter(|args| args.named_child_count() > 0)
        .and_then(|args| int_literal(parsed, args.named_child(0)));
    (true, status)
}

fn http_response_info(parsed: &ParsedFile, node: Node<'_>) -> (bool, Option<i64>) {
    let args: Vec<Node<'_>> = node
        .child_by_field_name("arguments")
        .map(named_children)
        .unwrap_or_default();
    if node.kind() == "new_expression" {
        let constructor = compact_text(&parsed.text, node.child_by_field_name("constructor"));
        if constructor == "Response" || constructor == "NextResponse" {
            return (
                true,
                status_from_options_obj(parsed, args.get(1).copied().filter(|_| args.len() >= MIN_TWO_ARGS)),
            );
        }
        return (false, None);
    }
    let callee = callee_of(&parsed.text, node);
    if WEB_RESPONSE_CALLEES.contains(&callee.as_ref()) {
        return (
            true,
            status_from_options_obj(parsed, args.get(1).copied().filter(|_| args.len() >= MIN_TWO_ARGS)),
        );
    }
    if let Some((receiver, method)) = callee.rsplit_once('.') {
        if HONO_RECEIVERS.contains(&receiver) && HONO_METHODS.contains(&method) {
            return (
                true,
                args.get(1)
                    .copied()
                    .filter(|_| args.len() >= MIN_TWO_ARGS)
                    .and_then(|node| int_literal(parsed, Some(node))),
            );
        }
    }
    express_response_status(parsed, node)
}

fn enclosing_catch_vars(parsed: &ParsedFile, node: Node<'_>) -> HashSet<String> {
    let mut names = HashSet::new();
    let mut parent = node.parent();
    while let Some(current) = parent {
        if FUNCTION_KINDS.contains(&current.kind()) {
            break;
        }
        if current.kind() == "catch_clause" {
            if let Some(param) = current.child_by_field_name("parameter") {
                if param.kind() == "identifier" {
                    names.insert(parsed.node_text(param).to_string());
                }
            }
        }
        parent = current.parent();
    }
    names
}

fn is_string_of_catch(parsed: &ParsedFile, sub: Node<'_>, catch_vars: &HashSet<String>) -> bool {
    if sub.kind() != "call_expression" || callee_of(&parsed.text, sub) != "String" {
        return false;
    }
    let first = sub
        .child_by_field_name("arguments")
        .filter(|args| args.named_child_count() > 0)
        .and_then(|args| args.named_child(0));
    first.is_some_and(|first| first.kind() == "identifier" && catch_vars.contains(parsed.node_text(first)))
}

fn is_template_of_catch(parsed: &ParsedFile, sub: Node<'_>, catch_vars: &HashSet<String>) -> bool {
    sub.kind() == "template_substitution"
        && subtree_nodes(sub)
            .into_iter()
            .any(|node| node.kind() == "identifier" && catch_vars.contains(parsed.node_text(node)))
}

fn member_error_kind(
    parsed: &ParsedFile,
    sub: Node<'_>,
    catch_vars: &HashSet<String>,
    is_5xx: bool,
) -> Option<&'static str> {
    if sub.kind() != "member_expression" {
        return None;
    }
    let object = parsed.text_of(sub.child_by_field_name("object")).unwrap_or("");
    if !catch_vars.contains(object) {
        return None;
    }
    let property = parsed.text_of(sub.child_by_field_name("property")).unwrap_or("");
    if property == "stack" {
        return Some("stack trace");
    }
    (is_5xx && property == "message").then_some("raw error message")
}

fn exposed_error_kind(
    parsed: &ParsedFile,
    args: Node<'_>,
    catch_vars: &HashSet<String>,
    is_5xx: bool,
) -> Option<&'static str> {
    let mut found_message = false;
    for sub in subtree_nodes(args) {
        if let Some(kind) = member_error_kind(parsed, sub, catch_vars, is_5xx) {
            if kind == "stack trace" {
                return Some(kind);
            }
            found_message = true;
            continue;
        }
        if is_5xx && (is_string_of_catch(parsed, sub, catch_vars) || is_template_of_catch(parsed, sub, catch_vars)) {
            found_message = true;
        }
    }
    found_message.then_some("raw error message")
}

fn script_http_error_findings(parsed: &ParsedFile, findings: &mut Vec<Finding>) {
    let mut reported: Vec<usize> = Vec::new();
    for node in parsed.nodes_of(&["call_expression", "new_expression"]) {
        let (is_response, status) = http_response_info(parsed, node);
        if !is_response {
            continue;
        }
        let Some(args) = node.child_by_field_name("arguments") else {
            continue;
        };
        let catch_vars = enclosing_catch_vars(parsed, node);
        if catch_vars.is_empty() {
            continue;
        }
        let is_5xx = status.is_some_and(|status| (HTTP_5XX_MIN..=HTTP_5XX_MAX).contains(&status));
        if let Some(kind) = exposed_error_kind(parsed, args, &catch_vars, is_5xx) {
            if !reported.contains(&line_of(node)) {
                reported.push(line_of(node));
                findings.push(error_finding(
                    parsed,
                    node,
                    format!("exposes {kind} in HTTP response; {ERROR_EXPOSURE_FIX}"),
                ));
            }
        }
    }
}

fn scan_script_defaults_and_errors(parsed: &ParsedFile, findings: &mut Vec<Finding>) {
    if parsed.text.contains("process.env") && (parsed.text.contains("||") || parsed.text.contains("??")) {
        script_env_fallback_findings(parsed, findings);
    }
    if parsed.text.contains("catch") {
        script_http_error_findings(parsed, findings);
    }
}

fn path_specifier_alias(parsed: &ParsedFile, spec: Node<'_>) -> Option<String> {
    if spec.kind() != "import_specifier" {
        return None;
    }
    let imported = parsed.text_of(spec.child_by_field_name("name"))?;
    if !PATH_JOIN_METHODS.contains(&imported) {
        return None;
    }
    Some(
        parsed
            .text_of(spec.child_by_field_name("alias"))
            .unwrap_or(imported)
            .to_string(),
    )
}

fn imported_path_fns(parsed: &ParsedFile) -> HashSet<String> {
    let mut names = HashSet::new();
    for statement in parsed.nodes_of(&["import_statement"]) {
        if !string_content(parsed, statement.child_by_field_name("source"))
            .is_some_and(|source| PATH_MODULE_SPECIFIERS.contains(&source.as_str()))
        {
            continue;
        }
        for spec in owned_nodes(statement, FUNCTION_KINDS) {
            if let Some(alias) = path_specifier_alias(parsed, spec) {
                names.insert(alias);
            }
        }
    }
    names
}

fn unwrap_await(mut node: Option<Node<'_>>) -> Option<Node<'_>> {
    while let Some(current) = node {
        if matches!(current.kind(), "await_expression" | "parenthesized_expression") {
            node = current.named_child(0);
        } else {
            return Some(current);
        }
    }
    None
}

fn is_route_param_expr(parsed: &ParsedFile, node: Option<Node<'_>>) -> bool {
    let Some(expression) = unwrap_await(node) else {
        return false;
    };
    if matches!(expression.kind(), "member_expression" | "subscript_expression") {
        return ROUTE_PARAM_OBJECTS
            .contains(&compact_text(&parsed.text, expression.child_by_field_name("object")).as_ref());
    }
    expression.kind() == "call_expression" && ROUTE_PARAM_CALLS.contains(&callee_of(&parsed.text, expression).as_ref())
}

fn is_route_param_source(parsed: &ParsedFile, node: Option<Node<'_>>) -> bool {
    unwrap_await(node).is_some_and(|expression| {
        let text = compact_text(&parsed.text, Some(expression));
        ROUTE_PARAM_OBJECTS.contains(&text.as_ref()) || is_route_param_expr(parsed, Some(expression))
    })
}

fn destructured_names(parsed: &ParsedFile, pattern: Node<'_>) -> Vec<String> {
    let mut names = Vec::new();
    for child in named_children(pattern) {
        let target = if child.kind() == "pair_pattern" {
            child.child_by_field_name("value")
        } else {
            Some(child)
        };
        if let Some(target) = target {
            if matches!(target.kind(), "shorthand_property_identifier_pattern" | "identifier") {
                names.push(parsed.node_text(target).to_string());
            }
        }
    }
    names
}

fn has_script_containment(parsed: &ParsedFile, function: Node<'_>, param_vars: &HashSet<String>) -> bool {
    for node in owned_nodes(function, FUNCTION_KINDS) {
        if node.kind() != "call_expression" {
            continue;
        }
        let callee = callee_of(&parsed.text, node);
        let (receiver, tail) = callee.rsplit_once('.').unwrap_or(("", callee.as_ref()));
        if matches!(tail, "relative" | "isAbsolute") {
            return true;
        }
        if tail == "startsWith"
            && !param_vars.contains(receiver)
            && !receiver.starts_with("req.")
            && !receiver.starts_with("request.")
            && !receiver.starts_with("params.")
        {
            return true;
        }
    }
    false
}

fn is_path_join_call(parsed: &ParsedFile, call: Node<'_>, imported_fns: &HashSet<String>) -> bool {
    let callee = callee_of(&parsed.text, call);
    matches!(callee.as_ref(), "path.join" | "path.resolve") || imported_fns.contains(callee.as_ref())
}

fn arg_uses_route_param(parsed: &ParsedFile, arg: Node<'_>, param_vars: &HashSet<String>) -> Option<String> {
    if is_route_param_expr(parsed, Some(arg)) {
        return Some(compact_text(&parsed.text, Some(arg)).to_string());
    }
    if arg.kind() != "identifier" {
        return None;
    }
    let name = parsed.node_text(arg);
    param_vars.contains(name).then(|| name.to_string())
}

fn record_param_declarator(parsed: &ParsedFile, node: Node<'_>, param_vars: &mut HashSet<String>) {
    if node.kind() != "variable_declarator" || !is_route_param_source(parsed, node.child_by_field_name("value")) {
        return;
    }
    let Some(name_node) = node.child_by_field_name("name") else {
        return;
    };
    if name_node.kind() == "identifier" {
        param_vars.insert(parsed.node_text(name_node).to_string());
    } else if name_node.kind() == "object_pattern" {
        param_vars.extend(destructured_names(parsed, name_node));
    }
}

fn scan_fn_path_joins(
    parsed: &ParsedFile,
    function: Node<'_>,
    imported_fns: &HashSet<String>,
    reported: &mut Vec<usize>,
    findings: &mut Vec<Finding>,
) {
    let mut param_vars: HashSet<String> = HashSet::new();
    let mut joins: Vec<(Node<'_>, String)> = Vec::new();
    for node in owned_nodes(function, FUNCTION_KINDS) {
        record_param_declarator(parsed, node, &mut param_vars);
        if node.kind() != "call_expression" || !is_path_join_call(parsed, node, imported_fns) {
            continue;
        }
        let args: Vec<Node<'_>> = node
            .child_by_field_name("arguments")
            .map(named_children)
            .unwrap_or_default();
        if let Some(hit) = args
            .into_iter()
            .find_map(|arg| arg_uses_route_param(parsed, arg, &param_vars))
        {
            joins.push((node, hit));
        }
    }
    if joins.is_empty() || has_script_containment(parsed, function, &param_vars) {
        return;
    }
    for (node, hit) in joins {
        let line = line_of(node);
        if !reported.contains(&line) {
            reported.push(line);
            findings.push(error_finding(
                parsed,
                node,
                format!("unvalidated path join with route parameter '{hit}'; {TRAVERSAL_FIX}"),
            ));
        }
    }
}

fn scan_script_paths(parsed: &ParsedFile, findings: &mut Vec<Finding>) {
    let text = &parsed.text;
    if !(text.contains("join") || text.contains("resolve"))
        || !(text.contains("params") || text.contains("query") || text.contains("req.param"))
    {
        return;
    }
    let imported_fns = imported_path_fns(parsed);
    let mut reported: Vec<usize> = Vec::new();
    for function in parsed.nodes_of(FUNCTION_KINDS) {
        let fn_text = parsed.text_of(Some(function)).unwrap_or("");
        if !fn_text.contains("join") && !fn_text.contains("resolve") {
            continue;
        }
        if fn_text.contains("params") || fn_text.contains("query") || fn_text.contains("req.param") {
            scan_fn_path_joins(parsed, function, &imported_fns, &mut reported, findings);
        }
    }
}

fn script_hash_context(parsed: &ParsedFile, call: Node<'_>) -> Option<String> {
    let mut parent = call.parent();
    while let Some(current) = parent {
        if FUNCTION_KINDS.contains(&current.kind()) {
            let name = script_context_name(parsed, current);
            return is_random_secret_context(&name).then_some(name);
        }
        if !matches!(current.kind(), "variable_declarator" | "assignment_expression") {
            parent = current.parent();
            continue;
        }
        let field = if current.kind() == "variable_declarator" {
            "name"
        } else {
            "left"
        };
        let target = parsed
            .text_of(current.child_by_field_name(field))
            .unwrap_or("")
            .rsplit('.')
            .next()
            .unwrap_or("");
        if !target.is_empty() && is_random_secret_context(target) {
            return Some(target.to_string());
        }
        parent = current.parent();
    }
    None
}

fn in_cookie_call(parsed: &ParsedFile, node: Node<'_>) -> bool {
    let mut parent = node.parent();
    while let Some(current) = parent {
        if current.kind() == "call_expression" {
            let tail = callee_of(&parsed.text, current);
            let tail = tail.rsplit('.').next().unwrap_or("");
            return matches!(tail, "cookie" | "setCookie" | "set");
        }
        parent = current.parent();
    }
    false
}

fn tls_and_cookie_pair_findings(parsed: &ParsedFile, findings: &mut Vec<Finding>) {
    for pair in parsed.nodes_of(&["pair"]) {
        let key = parsed
            .text_of(pair.child_by_field_name("key"))
            .unwrap_or("")
            .trim_matches(['"', '\''])
            .to_string();
        let Some(value) = pair
            .child_by_field_name("value")
            .filter(|value| value.kind() == "false")
        else {
            continue;
        };
        let _ = value;
        if key == "rejectUnauthorized" {
            findings.push(error_finding(
                parsed,
                pair,
                TLS_MSG.replace("{}", "rejectUnauthorized: false"),
            ));
        } else if matches!(key.as_str(), "httpOnly" | "secure") && in_cookie_call(parsed, pair) {
            findings.push(warning_finding(parsed, pair, COOKIE_MSG.replace("{}", &key)));
        }
    }
}

fn tls_env_findings(parsed: &ParsedFile, findings: &mut Vec<Finding>) {
    if !parsed.text.contains("NODE_TLS_REJECT_UNAUTHORIZED") {
        return;
    }
    for assign in parsed.nodes_of(&["assignment_expression"]) {
        let left = parsed.text_of(assign.child_by_field_name("left")).unwrap_or("");
        let right = parsed
            .text_of(assign.child_by_field_name("right"))
            .unwrap_or("")
            .trim_matches(['"', '\'']);
        if left.ends_with("NODE_TLS_REJECT_UNAUTHORIZED") && right == "0" {
            findings.push(error_finding(
                parsed,
                assign,
                TLS_MSG.replace("{}", "NODE_TLS_REJECT_UNAUTHORIZED=0"),
            ));
        }
    }
}

fn storage_finding(parsed: &ParsedFile, call: Node<'_>, callee: &str, args: Option<Node<'_>>) -> Option<Finding> {
    if !STORAGE_SET_CALLEES.contains(&callee) {
        return None;
    }
    let args = args.filter(|args| args.named_child_count() > 0)?;
    let key = string_content(parsed, args.named_child(0))?;
    AUTH_STORAGE_KEY_RE
        .is_match(&key)
        .then(|| warning_finding(parsed, call, STORAGE_MSG.replace("{}", &key)))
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
    let context = script_hash_context(parsed, call)?;
    Some(error_finding(
        parsed,
        call,
        WEAK_HASH_MSG.replacen("{}", &algorithm, 1).replacen("{}", &context, 1),
    ))
}

fn script_call_findings(parsed: &ParsedFile, call: Node<'_>, findings: &mut Vec<Finding>) {
    let callee = callee_of(&parsed.text, call);
    let args = call.child_by_field_name("arguments");
    let args_text = parsed.text_of(args).unwrap_or("");
    if args_text.contains("algorithms") && JWT_NONE_RE.is_match(args_text) {
        findings.push(error_finding(parsed, call, JWT_MSG));
    }
    if let Some(found) = storage_finding(parsed, call, &callee, args) {
        findings.push(found);
    }
    if let Some(found) = message_listener_finding(parsed, call, &callee, args) {
        findings.push(found);
    }
    if let Some(found) = create_hash_finding(parsed, call, &callee, args) {
        findings.push(found);
    }
}

fn scan_script_web_security(parsed: &ParsedFile, findings: &mut Vec<Finding>) {
    let text = &parsed.text;
    if text.contains("rejectUnauthorized") || text.contains("httpOnly") || text.contains("secure") {
        tls_and_cookie_pair_findings(parsed, findings);
    }
    tls_env_findings(parsed, findings);
    if !["Storage.setItem", "addEventListener", "createHash", "algorithms"]
        .iter()
        .any(|token| text.contains(token))
    {
        return;
    }
    for call in parsed.nodes_of(&["call_expression"]) {
        script_call_findings(parsed, call, findings);
    }
}

pub fn scan_script(parsed: &ParsedFile, findings: &mut Vec<Finding>) {
    scan_script_defaults_and_errors(parsed, findings);
    scan_script_crypto(parsed, findings);
    scan_script_paths(parsed, findings);
    scan_script_web_security(parsed, findings);
}
