use rustc_hash::{FxHashMap, FxHashSet};
use tree_sitter::Node;

use super::super::common::{self, Bindings, compact};
use super::CHECK_ID;
use crate::clients::literals::string_content;
use crate::clients::script_calls::ScriptScopes;
use crate::clients::script_imports::{binding_targets, import_bindings, is_type_only_import};
use crate::clients::syntax::ancestors;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::{FUNCTION_KINDS, ParsedFile, line_of};

pub const SYNC_FS_METHODS: &[&str] = &[
    "readFileSync",
    "writeFileSync",
    "appendFileSync",
    "readdirSync",
    "statSync",
    "lstatSync",
    "accessSync",
    "existsSync",
    "unlinkSync",
    "mkdirSync",
    "rmSync",
    "renameSync",
    "copyFileSync",
    "openSync",
    "closeSync",
    "readSync",
    "writeSync",
    "realpathSync",
    "readlinkSync",
    "fsyncSync",
];
const SYNC_CHILD_PROCESS_METHODS: &[&str] = &["execSync", "spawnSync", "execFileSync"];
const SYNC_CRYPTO_METHODS: &[&str] = &["pbkdf2Sync", "scryptSync"];
const SYNC_ZLIB_METHODS: &[&str] = &["gzipSync", "gunzipSync", "deflateSync", "inflateSync"];

type Candidates<'a> = Vec<(Node<'a>, &'a str, bool)>;
type CallCounts<'a> = FxHashMap<&'a str, usize>;

pub fn sync_methods(module: &str) -> Option<&'static [&'static str]> {
    match module {
        "fs" | "node:fs" => Some(SYNC_FS_METHODS),
        "child_process" | "node:child_process" => Some(SYNC_CHILD_PROCESS_METHODS),
        "crypto" | "node:crypto" => Some(SYNC_CRYPTO_METHODS),
        "zlib" | "node:zlib" => Some(SYNC_ZLIB_METHODS),
        _ => None,
    }
}

pub fn script_method_matches(target: &str, tail: &str, methods: &[&str]) -> bool {
    let target_method = target.split_once('/').map(|(_, method)| method).unwrap_or("");
    if !target_method.contains('/') {
        let method = if tail.is_empty() {
            target_method
        } else if target_method.is_empty() || target_method == "default" {
            tail
        } else {
            ""
        };
        return !tail.contains('.') && methods.contains(&method);
    }
    let qualified = common::binding_target(target, tail);
    let normalized = qualified.replace("/default/", "/");
    let method = normalized.split_once('/').map(|(_, rest)| rest).unwrap_or("");
    methods.contains(&method)
}

fn enclosing_script_function(node: Node<'_>) -> Option<Node<'_>> {
    ancestors(node)
        .into_iter()
        .find(|ancestor| FUNCTION_KINDS.contains(&ancestor.kind()) || ancestor.kind() == "generator_function")
}

fn is_script_async(function: Option<Node<'_>>) -> bool {
    function.is_some_and(super::super::common::async_token)
}

fn apply_targets(bindings: &mut Bindings, targets: Vec<(String, String)>, sync: bool, overridden: bool) {
    if sync {
        bindings.extend(targets);
    } else if overridden {
        for (name, _) in targets {
            bindings.remove(&name);
        }
    }
}

fn script_sync_bindings(parsed: &ParsedFile) -> Bindings {
    let mut bindings = Bindings::default();
    for statement in parsed.nodes_of(&["import_statement"]) {
        if is_type_only_import(statement) {
            continue;
        }
        let Some(source) = string_content(parsed, statement.child_by_field_name("source")) else {
            continue;
        };
        let sync = sync_methods(source.split('/').next().unwrap_or("")).is_some();
        let overridden = !sync && bindings.keys().any(|name| parsed.node_text(statement).contains(name));
        for binding in import_bindings(statement) {
            let targets = binding_targets(parsed, binding, &source, true);
            apply_targets(&mut bindings, targets, sync, overridden);
        }
    }
    bindings
}

fn script_candidate<'a>(
    parsed: &'a ParsedFile,
    call: Node<'a>,
    bindings: &Bindings,
    call_counts: &mut CallCounts<'a>,
) -> Option<(Node<'a>, &'a str, bool)> {
    let raw = common::text(parsed, call.child_by_field_name("function"));
    let (head, tail) = raw.split_once('.').unwrap_or((raw, ""));
    let target = bindings.get(head)?;
    *call_counts.entry(head).or_default() += 1;
    let module = target.split('/').next().unwrap_or("");
    let methods = sync_methods(module)?;
    if !script_method_matches(target, tail, methods) || !is_script_async(enclosing_script_function(call)) {
        return None;
    }
    Some((call, head, module == "fs" || module == "node:fs"))
}

fn possible_names(parsed: &ParsedFile, candidates: &Candidates<'_>, call_counts: &CallCounts<'_>) -> FxHashSet<String> {
    let heads: FxHashSet<&str> = candidates.iter().map(|(_, head, _)| *head).collect();
    heads
        .into_iter()
        .filter(|head| {
            let accounted = call_counts.get(*head).copied().unwrap_or(0) + 1;
            parsed.text.matches(*head).take(accounted + 1).count() > accounted
        })
        .map(str::to_string)
        .collect()
}

fn script_finding(
    parsed: &ParsedFile,
    call: Node<'_>,
    head: &str,
    is_fs: bool,
    possible: &FxHashSet<String>,
    scopes: &mut ScriptScopes,
) -> Option<Finding> {
    if possible.contains(head) && scopes.is_shadowed(parsed, call, head, false) {
        return None;
    }
    let fix = if is_fs {
        "await a Node fs/promises API"
    } else {
        "await an async Node API"
    };
    Some(common::check_finding!(
        parsed,
        line_of(call),
        Severity::Error,
        format!(
            "'{}' blocks the event loop inside an async function; {fix}",
            compact(parsed, call.child_by_field_name("function"))
        ),
    ))
}

pub fn script_blocking_findings(parsed: &ParsedFile) -> Vec<Finding> {
    let bindings = script_sync_bindings(parsed);
    if bindings.is_empty() {
        return Vec::new();
    }
    let mut call_counts = FxHashMap::default();
    let candidates: Candidates<'_> = parsed
        .nodes_of(&["call_expression"])
        .into_iter()
        .filter_map(|call| script_candidate(parsed, call, &bindings, &mut call_counts))
        .collect();
    if candidates.is_empty() {
        return Vec::new();
    }
    let possible = possible_names(parsed, &candidates, &call_counts);
    let mut scopes = ScriptScopes::new();
    candidates
        .into_iter()
        .filter_map(|(call, head, is_fs)| script_finding(parsed, call, head, is_fs, &possible, &mut scopes))
        .collect()
}
