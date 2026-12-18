mod python;
mod rust;

use tree_sitter::Node;

use super::common::Bindings;
use crate::checks::definitions::{CheckLanguages, FileCheck};
use crate::clients::script_calls::{ScriptScopes, script_bindings};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::{Language, ParsedFile, line_of, named_children};

const CHECK_ID: &str = "SAFE-5";
const SCRIPT_ASYNC_PREFIXES: &[&str] = &[
    "axios",
    "node-fetch",
    "undici",
    "fs/promises",
    "node:fs/promises",
    "timers/promises",
    "node:timers/promises",
];
const HTTP_METHODS: &[&str] = &["get", "post", "put", "patch", "delete", "head", "options", "request"];
const FS_METHODS: &[&str] = &[
    "readFile",
    "writeFile",
    "appendFile",
    "readdir",
    "stat",
    "lstat",
    "access",
    "unlink",
    "mkdir",
    "rm",
    "rename",
    "copyFile",
    "open",
];

pub const CHECK: FileCheck = FileCheck {
    check_id: CHECK_ID,
    title: "Dropped Tasks and Cancellation",
    summary: concat!(
        "Python asyncio tasks created and dropped as a bare statement, and except clauses that catch CancelledError, ",
        "or BaseException in an async def, without re-raising it. JS/TS bare calls to imported axios, node-fetch/undici ",
        "fetch, and Node fs/timers promise APIs; assigned, returned, awaited and explicitly handled promises are exempt. ",
        "Rust bare or `_`-assigned tokio::spawn, tokio::task spawns, async_std::task::spawn, smol::spawn, and ",
        "std::thread::spawn/thread::spawn calls drop their handles; named, returned, awaited, collected, and explicitly ",
        "handled handles and test scopes are exempt. Generic floating promises and cancellation equivalence are not inferred."
    ),
    languages: CheckLanguages::All,
    run: check_task_ownership,
};

fn may_drop_task(parsed: &ParsedFile) -> bool {
    if parsed.language == Language::Rust && super::rust_paths::is_cargo_support(parsed) {
        return false;
    }
    match parsed.language {
        Language::Python => {
            parsed.text.contains("create_task")
                || parsed.text.contains("ensure_future")
                || (parsed.text.contains("async") && parsed.text.contains("except"))
        }
        Language::Rust => parsed.text.contains("spawn"),
        language if language.is_script() => {
            (parsed.text.contains("axios")
                || parsed.text.contains("node-fetch")
                || parsed.text.contains("undici")
                || parsed.text.contains("promises"))
                && parsed.has_kind("import_statement")
        }
        _ => false,
    }
}

fn is_known_operation(parsed: &ParsedFile, call: Node<'_>, bindings: &Bindings, scopes: &mut ScriptScopes) -> bool {
    let callee = super::common::text(parsed, call.child_by_field_name("function"));
    let (head, tail) = callee.split_once('.').unwrap_or((callee, ""));
    let Some(binding) = bindings.get(head) else {
        return false;
    };
    let target = super::common::binding_target(binding, tail);
    let normalized = target.replace("/default/", "/");
    let fs_method = normalized
        .strip_prefix("fs/promises/")
        .or_else(|| normalized.strip_prefix("node:fs/promises/"));
    let timer_method = normalized
        .strip_prefix("timers/promises/")
        .or_else(|| normalized.strip_prefix("node:timers/promises/"));
    let known = matches!(normalized.as_str(), "node-fetch/default" | "undici/fetch")
        || fs_method.is_some_and(|method| FS_METHODS.contains(&method))
        || timer_method.is_some_and(|method| matches!(method, "setTimeout" | "setImmediate"))
        || target == "axios/default"
        || (normalized.starts_with("axios/")
            && HTTP_METHODS.contains(&normalized.strip_prefix("axios/").unwrap_or("")));
    known && !scopes.is_shadowed(parsed, call, head, false)
}

fn operation_finding(
    parsed: &ParsedFile,
    call: Node<'_>,
    bindings: &Bindings,
    scopes: &mut ScriptScopes,
) -> Option<Finding> {
    if call.kind() != "call_expression" || !is_known_operation(parsed, call, bindings, scopes) {
        return None;
    }
    Some(super::common::check_finding!(
        parsed,
        line_of(call),
        Severity::Error,
        format!(
            "'{}(...)' drops a known asynchronous operation; await, return, or retain and handle its promise",
            super::common::compact(parsed, call.child_by_field_name("function"))
        ),
    ))
}

fn dropped_operations(parsed: &ParsedFile) -> Vec<Finding> {
    let bindings: Bindings = script_bindings(parsed)
        .into_iter()
        .filter(|(_, target)| SCRIPT_ASYNC_PREFIXES.iter().any(|prefix| target.starts_with(prefix)))
        .collect();
    if bindings.is_empty() {
        return Vec::new();
    }
    let mut scopes = ScriptScopes::new();
    parsed
        .nodes_of(&["expression_statement"])
        .into_iter()
        .flat_map(|statement| named_children(statement))
        .filter_map(|call| operation_finding(parsed, call, &bindings, &mut scopes))
        .collect()
}

pub fn check_task_ownership(parsed: &ParsedFile) -> Vec<Finding> {
    if !may_drop_task(parsed) {
        return Vec::new();
    }
    if parsed.language == Language::Rust {
        return rust::dropped_tasks(parsed);
    }
    if parsed.language.is_script() {
        return dropped_operations(parsed);
    }
    if parsed.language != Language::Python {
        return Vec::new();
    }
    let bindings = super::common::python_bindings(parsed);
    let mut findings = Vec::new();
    if parsed.text.contains("create_task") || parsed.text.contains("ensure_future") {
        findings.extend(python::dropped_tasks(parsed, &bindings));
    }
    if parsed.text.contains("async") && parsed.text.contains("except") && parsed.has_kind("except_clause") {
        findings.extend(python::swallowed_cancellations(parsed, &bindings));
    }
    findings.sort_by_key(|finding| finding.line);
    findings
}
