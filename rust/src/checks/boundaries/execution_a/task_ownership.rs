//! SAFE-5: dropped tasks and swallowed cancellation.

use std::sync::LazyLock;

use regex::Regex;
use rustc_hash::{FxHashMap, FxHashSet};
use tree_sitter::Node;

use super::common::{self, Bindings, compact, text};
use crate::checks::definitions::{CheckLanguages, FileCheck};
use crate::clients::script_calls::{ScriptScopes, script_bindings};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::parsing::is_async;
use crate::syntax::python_scopes::{ancestors, own_nodes};
use crate::syntax::{Language, NESTED_SCOPE_KINDS, ParsedFile, line_of, named_children};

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
const TASK_FACTORIES: &[&str] = &["asyncio.create_task", "asyncio.ensure_future"];
const CANCELLED_ERRORS: &[&str] = &["asyncio.CancelledError", "asyncio.exceptions.CancelledError"];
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
const STR_CALLS: &[&str] = &["str", "repr", "type"];

static LOOP_RECEIVER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\A([\w.]*\.)?\w*loop(\(\))?\z").expect("valid loop receiver regex"));

fn async_targets() -> FxHashSet<String> {
    let mut targets: FxHashSet<String> = ["node-fetch/default", "undici/fetch"]
        .into_iter()
        .map(str::to_string)
        .collect();
    for module in ["fs/promises", "node:fs/promises"] {
        for method in FS_METHODS {
            targets.insert(format!("{module}/{method}"));
        }
    }
    for module in ["timers/promises", "node:timers/promises"] {
        for method in ["setTimeout", "setImmediate"] {
            targets.insert(format!("{module}/{method}"));
        }
    }
    targets
}

fn dropped_tasks(parsed: &ParsedFile, bindings: &Bindings) -> Vec<Finding> {
    let mut findings = Vec::new();
    for call in parsed.nodes_of(&["call"]) {
        let Some(parent) = call.parent() else {
            continue;
        };
        let statement = if parent.kind() == "expression_statement" {
            parent.parent().unwrap_or(parent)
        } else {
            parent
        };
        if !matches!(statement.kind(), "module" | "block") {
            continue;
        }
        let callee = compact(parsed, call.child_by_field_name("function"));
        let (receiver, method) = callee.rsplit_once('.').unwrap_or(("", callee.as_str()));
        let is_spawn = (method == "create_task" && LOOP_RECEIVER.is_match(receiver))
            || common::qualified(&callee, bindings)
                .is_some_and(|qualified| TASK_FACTORIES.contains(&qualified.as_str()));
        if is_spawn {
            findings.push(common::finding(
                parsed,
                CHECK_ID,
                line_of(call),
                Severity::Error,
                format!("'{callee}(...)' creates a task and drops its reference; keep the task and await it, or spawn it in a TaskGroup"),
            ));
        }
    }
    findings
}

fn caught_names(parsed: &ParsedFile, clause: Node<'_>) -> Vec<String> {
    let caught = clause.child_by_field_name("value");
    let caught = caught.map(|node| {
        if node.kind() == "as_pattern" {
            named_children(node).into_iter().next().unwrap_or(node)
        } else {
            node
        }
    });
    let Some(caught) = caught else {
        return Vec::new();
    };
    let nodes = if matches!(caught.kind(), "tuple" | "parenthesized_expression") {
        named_children(caught)
    } else {
        vec![caught]
    };
    nodes
        .into_iter()
        .map(|node| parsed.node_text(node).to_string())
        .collect()
}

fn can_be_cancelled(clause: Node<'_>) -> bool {
    let mut chain = Vec::new();
    for scope in ancestors(clause) {
        chain.push(scope);
        if NESTED_SCOPE_KINDS.contains(&scope.kind()) {
            break;
        }
    }
    let Some(last) = chain.last() else {
        return false;
    };
    if !is_async(*last)
        || chain
            .iter()
            .any(|scope| matches!(scope.kind(), "except_clause" | "finally_clause"))
    {
        return false;
    }
    let Some(body) = chain[0].child_by_field_name("body") else {
        return false;
    };
    own_nodes(body, NESTED_SCOPE_KINDS, None).into_iter().any(|node| {
        !NESTED_SCOPE_KINDS.contains(&node.kind())
            && (is_async(node)
                || (node.kind() == "await"
                    && node
                        .named_child(0)
                        .is_some_and(|child| !matches!(child.kind(), "identifier" | "attribute" | "subscript"))))
    })
}

fn catches_cancellation(parsed: &ParsedFile, clause: Node<'_>, bindings: &Bindings) -> bool {
    let names = caught_names(parsed, clause);
    if names.iter().any(|name| {
        common::qualified(name, bindings).is_some_and(|qualified| CANCELLED_ERRORS.contains(&qualified.as_str()))
    }) {
        return can_be_cancelled(clause);
    }
    if (!names.is_empty() && !names.iter().any(|name| name == "BaseException")) || !can_be_cancelled(clause) {
        return false;
    }
    let Some(parent) = clause.parent() else {
        return true;
    };
    let siblings = named_children(parent);
    let position = siblings
        .iter()
        .position(|sibling| sibling.id() == clause.id())
        .unwrap_or(0);
    !siblings[..position].iter().any(|sibling| {
        caught_names(parsed, *sibling).iter().any(|name| {
            common::qualified(name, bindings).is_some_and(|qualified| CANCELLED_ERRORS.contains(&qualified.as_str()))
        })
    })
}

fn uses_caught_value(parsed: &ParsedFile, reference: Node<'_>) -> bool {
    let Some(parent) = reference.parent() else {
        return false;
    };
    let Some(holder) = parent.parent() else {
        return false;
    };
    if parent.kind() == "interpolation" {
        return false;
    }
    if parent.kind() == "keyword_argument" {
        return parent.child_by_field_name("value") == Some(reference)
            && text(parsed, parent.child_by_field_name("name")) != "exc_info";
    }
    let holder_callee = compact(parsed, holder.child_by_field_name("function"));
    parent.kind() != "argument_list" || !STR_CALLS.contains(&holder_callee.as_str())
}

fn propagates(parsed: &ParsedFile, clause: Node<'_>) -> bool {
    let caught = clause.child_by_field_name("value");
    let alias = caught.and_then(|caught| caught.child_by_field_name("alias"));
    let Some(block) = named_children(clause).last().copied() else {
        return false;
    };
    let nodes: Vec<Node<'_>> = own_nodes(block, NESTED_SCOPE_KINDS, None)
        .into_iter()
        .filter(|node| !NESTED_SCOPE_KINDS.contains(&node.kind()))
        .collect();
    nodes.iter().any(|node| node.kind() == "raise_statement")
        || nodes.iter().any(|node| {
            if node.kind() != "identifier" {
                return false;
            }
            let value = parsed.node_text(*node);
            let matched = alias.is_some_and(|alias| parsed.node_text(alias) == value) || value == "add_note";
            matched && uses_caught_value(parsed, *node)
        })
}

fn swallowed_cancellations(parsed: &ParsedFile, bindings: &Bindings) -> Vec<Finding> {
    let mut findings = Vec::new();
    for clause in parsed.nodes_of(&["except_clause"]) {
        if catches_cancellation(parsed, clause, bindings) && !propagates(parsed, clause) {
            let caught = clause.child_by_field_name("value");
            let head = match caught {
                Some(caught) => {
                    let value = parsed.node_text(caught);
                    format!("except {}", value.split_whitespace().collect::<Vec<_>>().join(" "))
                }
                None => "except".to_string(),
            };
            findings.push(common::finding(
                parsed,
                CHECK_ID,
                line_of(clause),
                Severity::Error,
                format!("'{head}' swallows the task's cancellation; re-raise it with a bare 'raise' after the cleanup"),
            ));
        }
    }
    findings
}

fn is_known_operation(
    parsed: &ParsedFile,
    call: Node<'_>,
    bindings: &Bindings,
    scopes: &mut ScriptScopes,
    async_targets: &FxHashSet<String>,
) -> bool {
    let callee = text(parsed, call.child_by_field_name("function"));
    let (head, tail) = callee.split_once('.').unwrap_or((callee, ""));
    let Some(binding) = bindings.get(head) else {
        return false;
    };
    let target = if tail.is_empty() {
        binding.clone()
    } else {
        format!("{binding}/{}", tail.replace('.', "/"))
    };
    let normalized = target.replace("/default/", "/");
    let known = async_targets.contains(&normalized)
        || target == "axios/default"
        || (normalized.starts_with("axios/")
            && HTTP_METHODS.contains(&normalized.strip_prefix("axios/").unwrap_or("")));
    known && !scopes.is_shadowed(parsed, call, head, false)
}

fn dropped_operations(parsed: &ParsedFile) -> Vec<Finding> {
    let bindings: FxHashMap<String, String> = script_bindings(parsed)
        .into_iter()
        .filter(|(_, target)| SCRIPT_ASYNC_PREFIXES.iter().any(|prefix| target.starts_with(prefix)))
        .collect();
    if bindings.is_empty() {
        return Vec::new();
    }
    let async_targets = async_targets();
    let mut scopes = ScriptScopes::new();
    let mut findings = Vec::new();
    for statement in parsed.nodes_of(&["expression_statement"]) {
        for call in named_children(statement) {
            if call.kind() != "call_expression"
                || !is_known_operation(parsed, call, &bindings, &mut scopes, &async_targets)
            {
                continue;
            }
            findings.push(common::finding(
                parsed,
                CHECK_ID,
                line_of(call),
                Severity::Error,
                format!(
                    "'{}(...)' drops a known asynchronous operation; await, return, or retain and handle its promise",
                    compact(parsed, call.child_by_field_name("function"))
                ),
            ));
        }
    }
    findings
}

fn may_drop_task(parsed: &ParsedFile) -> bool {
    match parsed.language {
        Language::Python => {
            parsed.text.contains("create_task")
                || parsed.text.contains("ensure_future")
                || (parsed.text.contains("async") && parsed.text.contains("except"))
        }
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

pub fn check_task_ownership(parsed: &ParsedFile) -> Vec<Finding> {
    if !may_drop_task(parsed) {
        return Vec::new();
    }
    if parsed.language.is_script() {
        return dropped_operations(parsed);
    }
    if parsed.language != Language::Python {
        return Vec::new();
    }
    let bindings = common::python_bindings(parsed);
    let mut findings = Vec::new();
    if parsed.text.contains("create_task") || parsed.text.contains("ensure_future") {
        findings.extend(dropped_tasks(parsed, &bindings));
    }
    if parsed.text.contains("async") && parsed.text.contains("except") && parsed.has_kind("except_clause") {
        findings.extend(swallowed_cancellations(parsed, &bindings));
    }
    findings.sort_by_key(|finding| finding.line);
    findings
}

pub const CHECK: FileCheck = FileCheck {
    check_id: CHECK_ID,
    title: "Dropped Tasks and Cancellation",
    summary: "Python asyncio tasks created and dropped as a bare statement, and except clauses that catch CancelledError, or BaseException in an async def, without re-raising it. JS/TS bare calls to imported axios, node-fetch/undici fetch, and Node fs/timers promise APIs; assigned, returned, awaited and explicitly handled promises are exempt. Generic floating promises and cancellation equivalence are not inferred.",
    languages: CheckLanguages::All,
    run: check_task_ownership,
};

#[cfg(test)]
mod tests {
    use super::*;

    fn findings(path: &str, source: &str) -> Vec<Finding> {
        check_task_ownership(&common::parse(path, Language::Python, source))
    }

    fn script_findings(extension: &str, source: &str) -> Vec<Finding> {
        let language = match extension {
            "js" => Language::JavaScript,
            "tsx" => Language::Tsx,
            _ => Language::TypeScript,
        };
        check_task_ownership(&common::parse(&format!("services/files.{extension}"), language, source))
    }

    const TASKS: &str = "import asyncio\nimport asyncio as aio\nfrom asyncio import create_task, ensure_future\n\n\nasync def refresh_rates(rate_source, loop):\n    asyncio.create_task(rate_source.fetch())\n    aio.ensure_future(rate_source.fetch())\n    create_task(rate_source.fetch())\n    ensure_future(rate_source.fetch())\n    loop.create_task(rate_source.fetch())\n    asyncio.get_running_loop().create_task(rate_source.fetch())\n    task = asyncio.create_task(rate_source.fetch())\n    pending = [asyncio.create_task(rate_source.fetch())]\n    pending.append(asyncio.create_task(rate_source.fetch()))\n    await asyncio.create_task(rate_source.fetch())\n    async with asyncio.TaskGroup() as task_group:\n        task_group.create_task(rate_source.fetch())\n    scheduler.create_task(rate_source.fetch())\n    await asyncio.gather(task, *pending)\n    return asyncio.create_task(rate_source.fetch())\n";

    const CANCELLATION: &str = "import asyncio\nfrom asyncio import CancelledError\n\n\nasync def refresh_rates(rate_source):\n    try:\n        await rate_source.fetch()\n    except asyncio.CancelledError:\n        rate_source.close()\n    try:\n        async for rate in rate_source.stream():\n            rate_source.store(rate)\n    except (ValueError, CancelledError):\n        rate_source.close()\n    try:\n        await rate_source.fetch()\n    except BaseException:\n        rate_source.close()\n    try:\n        await rate_source.fetch()\n    except:\n        rate_source.close()\n    try:\n        await rate_source.fetch()\n    except asyncio.CancelledError:\n        rate_source.close()\n        raise\n    try:\n        await rate_source.fetch()\n    except BaseException as error:\n        raise RefreshFailed() from error\n    try:\n        await rate_source.fetch()\n    except asyncio.CancelledError as error:\n        cancelled = error\n    try:\n        await rate_source.fetch()\n    except BaseException as error:\n        failures.append(error)\n    try:\n        await rate_source.fetch()\n    except Exception:\n        rate_source.close()\n    try:\n        rate_source.pending.result()\n    except asyncio.CancelledError:\n        rate_source.close()\n    raise cancelled\n\n\nasync def stop_refresh(refresh_task, rate_source):\n    refresh_task.cancel()\n    try:\n        await refresh_task\n    except asyncio.CancelledError:\n        pass\n    try:\n        await rate_source.fetch()\n    except BaseException:\n        try:\n            await rate_source.close()\n        except BaseException:\n            rate_source.abort()\n        raise\n\n\ndef close_rates(rate_source):\n    try:\n        rate_source.close()\n    except (BaseException, asyncio.CancelledError):\n        rate_source.abort()\n";

    #[test]
    fn dropped_tasks_are_errors() {
        let found = findings("rates.py", TASKS);
        let expected: Vec<(usize, Severity)> = (7..=12).map(|line| (line, Severity::Error)).collect();
        assert_eq!(
            found
                .iter()
                .map(|finding| (finding.line, finding.severity))
                .collect::<Vec<_>>(),
            expected
        );
    }

    #[test]
    fn swallowed_cancellations_are_errors() {
        let found = findings("rates.py", CANCELLATION);
        assert_eq!(
            found
                .iter()
                .map(|finding| (finding.line, finding.severity))
                .collect::<Vec<_>>(),
            [
                (8, Severity::Error),
                (13, Severity::Error),
                (17, Severity::Error),
                (21, Severity::Error)
            ]
        );
        assert_eq!(
            found[0].message,
            "'except asyncio.CancelledError' swallows the task's cancellation; re-raise it with a bare 'raise' after the cleanup"
        );
    }

    #[test]
    fn unimported_names_are_not_resolved() {
        let source = "async def refresh(asyncio):\n    asyncio.create_task(job())\n    try:\n        await job()\n    except asyncio.CancelledError:\n        pass\n";
        assert!(findings("rates.py", source).is_empty());
    }

    #[test]
    fn formatted_or_logged_cancellation_is_still_swallowed() {
        let source = "import asyncio\n\n\nasync def publish_rates(rate_source, setup_error):\n    try:\n        await rate_source.publish()\n    except asyncio.CancelledError as error:\n        logger.warning(f\"publish stopped: {error!r}\", reason=str(error), exc_info=error)\n    try:\n        await rate_source.publish()\n    except asyncio.CancelledError:\n        return\n    except BaseException as error:\n        failures.append(error)\n    try:\n        await rate_source.close()\n    except BaseException as cleanup_error:\n        setup_error.add_note(f\"cleanup failed: {cleanup_error!r}\")\n";
        assert_eq!(
            findings("rates.py", source)
                .iter()
                .map(|finding| (finding.line, finding.severity))
                .collect::<Vec<_>>(),
            [(7, Severity::Error), (11, Severity::Error)]
        );
    }

    #[test]
    fn script_bare_known_operations_are_dropped() {
        let source = "import axios from 'axios';\nimport { readFile } from 'node:fs/promises';\nimport fetchRemote from 'node-fetch';\nasync function load() {\n  axios.get('https://example.com');\n  readFile('data');\n  fetchRemote('https://example.com');\n  await readFile('data');\n  const promise = axios.get('https://example.com');\n  axios.get('https://example.com').catch(handle);\n  void readFile('data');\n  unknown.fetch();\n  return promise;\n}\nfunction shadowed(axios) { axios.get('https://example.com'); }\n";
        for extension in ["js", "ts", "tsx"] {
            let found = script_findings(extension, source);
            assert_eq!(
                found
                    .iter()
                    .map(|finding| (finding.line, finding.severity))
                    .collect::<Vec<_>>(),
                [(5, Severity::Error), (6, Severity::Error), (7, Severity::Error)],
                "{extension}"
            );
        }
    }

    #[test]
    fn script_type_imports_and_reassigned_clients_are_not_guessed() {
        let source = "import type { readFile } from 'node:fs/promises';\nimport type fs from 'node:fs';\nasync function load(fs) {\n  fs.readFileSync('data');\n  readFile('data');\n  requests.get('url');\n}\n";
        assert!(script_findings("ts", source).is_empty());
        let reassigned = "import { type readFile, writeFile } from 'node:fs/promises';\nimport axios from 'axios';\naxios = replacement;\nfunction load() {\n  readFile('data');\n  writeFile('data', 'value');\n  axios.get('url');\n}\n";
        assert_eq!(
            script_findings("ts", reassigned)
                .iter()
                .map(|finding| finding.line)
                .collect::<Vec<_>>(),
            [6]
        );
    }

    #[test]
    fn namespace_imports_are_dropped() {
        let source = "import * as files from 'node:fs';\nimport * as promises from 'node:fs/promises';\nconst load = async () => files.readFileSync('data');\nclass Store {\n  async load() { files.readFileSync('data'); promises.readFile('data'); }\n}\n";
        assert_eq!(
            script_findings("ts", source)
                .iter()
                .map(|finding| (finding.line, finding.severity))
                .collect::<Vec<_>>(),
            [(5, Severity::Error)]
        );
    }
}
