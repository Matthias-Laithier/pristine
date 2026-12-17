//! SAFE-19: disabled TLS verification and unmanaged resources.

use rustc_hash::FxHashSet;
use tree_sitter::Node;

use super::common::{self, Bindings, compact, keyword_values, positional_arguments, text};
use crate::checks::definitions::{CheckLanguages, FileCheck};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::parsing::owned_nodes;
use crate::syntax::python_scopes::ancestors;
use crate::syntax::{Language, ParsedFile, line_of, named_children};

const CHECK_ID: &str = "SAFE-19";
const TLS_KEYWORDS: &[&str] = &["verify", "ssl"];
const TLS_ROOTS: &[&str] = &["httpx", "requests", "aiohttp", "urllib", "urllib3", "ssl"];
const CONNECTORS: &[&str] = &["Client", "AsyncClient", "Session", "ClientSession", "TCPConnector"];
const HTTP_METHODS: &[&str] = &["get", "post", "put", "patch", "delete", "head", "options", "request"];
const RESOURCE_TOKENS: &[&str] = &["open(", "NamedTemporaryFile", "Popen", ".acquire("];
const TLS_FIX: &str = "keep TLS certificate verification enabled and configure trusted CA certificates instead";
const MANAGED_CLIENTS: &[&str] = &["httpx.Client", "httpx.AsyncClient", "aiohttp.ClientSession"];
const MANAGED_RESOURCES: &[&str] = &[
    "builtins.open",
    "io.open",
    "tempfile.NamedTemporaryFile",
    "subprocess.Popen",
];
const CLOSE_METHODS: &[&str] = &["close", "aclose"];
const ENTER_METHODS: &[&str] = &["enter_context", "enter_async_context"];
const FINALLY_METHODS: &[&str] = &["close", "release", "wait", "communicate"];
const SCOPE_BREAKS: &[&str] = &["function_definition", "lambda"];
const DIRECT_EXITS: &[&str] = &["with_item", "return_statement", "yield"];
const CONDITIONAL_TESTS: &[&str] = &[
    "if_statement",
    "elif_clause",
    "while_statement",
    "not_operator",
    "conditional_expression",
];
const CLIENT_FIX: &str =
    "open HTTP clients with 'with' / 'async with' or inject a shared client from the composition root";
type FunctionCalls<'a> = Vec<(Node<'a>, Vec<(Node<'a>, Kind, String, String)>)>;
const RESOURCE_FIX: &str = "manage resources with 'with' / 'ExitStack' or clean them up in a 'try...finally' block";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Client,
    Resource,
    Lock,
}

fn unwrap_parens(mut node: Option<Node<'_>>) -> Option<Node<'_>> {
    while let Some(current) = node {
        if current.kind() != "parenthesized_expression" {
            return Some(current);
        }
        node = named_children(current).first().copied();
    }
    None
}

fn may_violate_transport_safety(parsed: &ParsedFile) -> bool {
    if parsed.is_test {
        return false;
    }
    if parsed.language.is_script() {
        return parsed.text.contains("rejectUnauthorized") && parsed.text.contains("false");
    }
    if parsed.language != Language::Python {
        return false;
    }
    (parsed.text.contains("False") && (parsed.text.contains("verify") || parsed.text.contains("ssl")))
        || (parsed.text.contains("httpx") && parsed.text.contains("Client"))
        || (parsed.text.contains("aiohttp") && parsed.text.contains("ClientSession"))
        || RESOURCE_TOKENS.iter().any(|token| parsed.text.contains(token))
}

fn python_tls_findings(parsed: &ParsedFile, bindings: &Bindings) -> Vec<Finding> {
    let has_tls = bindings
        .values()
        .any(|target| TLS_ROOTS.contains(&target.split('.').next().unwrap_or("")));
    let stops = ["call", "expression_statement", "function_definition"];
    let mut findings = Vec::new();
    for keyword in parsed.nodes_of(&["keyword_argument"]) {
        let name = text(parsed, keyword.child_by_field_name("name"));
        let Some(value) = unwrap_parens(keyword.child_by_field_name("value")) else {
            continue;
        };
        if !TLS_KEYWORDS.contains(&name) || value.kind() != "false" {
            continue;
        }
        let Some(call) = ancestors(keyword)
            .into_iter()
            .find(|ancestor| stops.contains(&ancestor.kind()))
        else {
            continue;
        };
        if call.kind() != "call" {
            continue;
        }
        let raw = compact(parsed, call.child_by_field_name("function"));
        let qualified = common::qualified(&raw, bindings).unwrap_or_else(|| raw.clone());
        let tail = common::tail(&raw);
        if TLS_ROOTS.contains(&qualified.split('.').next().unwrap_or(""))
            || CONNECTORS.contains(&tail)
            || (has_tls && HTTP_METHODS.contains(&tail))
        {
            findings.push(common::finding(
                parsed,
                CHECK_ID,
                line_of(keyword),
                Severity::Error,
                format!("disables TLS certificate verification ('{name}=False'); {TLS_FIX}"),
            ));
        }
    }
    findings
}

fn is_attr_assign(node: Node<'_>) -> bool {
    node.kind() == "assignment"
        && node
            .child_by_field_name("left")
            .is_some_and(|left| left.kind() == "attribute")
}

fn in_context_or_return(parsed: &ParsedFile, node: Node<'_>) -> bool {
    for ancestor in ancestors(node) {
        if SCOPE_BREAKS.contains(&ancestor.kind()) {
            return false;
        }
        if DIRECT_EXITS.contains(&ancestor.kind()) || is_attr_assign(ancestor) {
            return true;
        }
        if ancestor.kind() == "call"
            && ENTER_METHODS.contains(&common::tail(&compact(
                parsed,
                ancestor.child_by_field_name("function"),
            )))
        {
            return true;
        }
    }
    false
}

fn direct_ids(parsed: &ParsedFile, node: Node<'_>) -> FxHashSet<String> {
    let mut ids = FxHashSet::default();
    for child in named_children(node) {
        let Some(unwrapped) = unwrap_parens(Some(child)) else {
            continue;
        };
        let items = if matches!(unwrapped.kind(), "tuple" | "expression_list") {
            named_children(unwrapped)
        } else {
            vec![unwrapped]
        };
        for item in items {
            if item.kind() == "identifier" {
                ids.insert(parsed.node_text(item).to_string());
            }
        }
    }
    ids
}

fn managed_names(parsed: &ParsedFile, node: Node<'_>) -> FxHashSet<String> {
    let mut names = FxHashSet::default();
    match node.kind() {
        "call" => {
            let Some(arguments) = node.child_by_field_name("arguments") else {
                return names;
            };
            if ENTER_METHODS.contains(&common::tail(&compact(parsed, node.child_by_field_name("function")))) {
                names.extend(direct_ids(parsed, arguments));
            }
        }
        "with_item" => {
            let Some(value) = node
                .child_by_field_name("value")
                .or_else(|| named_children(node).first().copied())
            else {
                return names;
            };
            let inner = if value.kind() == "as_pattern" {
                named_children(value).first().copied().unwrap_or(value)
            } else {
                value
            };
            if let Some(unwrapped) = unwrap_parens(Some(inner))
                && unwrapped.kind() == "identifier"
            {
                names.insert(parsed.node_text(unwrapped).to_string());
            }
        }
        "return_statement" | "yield" => names.extend(direct_ids(parsed, node)),
        _ if is_attr_assign(node) => {
            if let Some(right) = unwrap_parens(node.child_by_field_name("right"))
                && right.kind() == "identifier"
            {
                names.insert(parsed.node_text(right).to_string());
            }
        }
        _ => {}
    }
    names
}

fn classify_call(parsed: &ParsedFile, call: Node<'_>, bindings: &Bindings) -> Option<(Kind, String, String)> {
    let raw = compact(parsed, call.child_by_field_name("function"));
    let qualified = common::qualified(&raw, bindings);
    if let Some(qualified) = qualified.as_ref()
        && MANAGED_CLIENTS.contains(&qualified.as_str())
    {
        return Some((Kind::Client, qualified.clone(), String::new()));
    }
    if (raw == "open" && !bindings.contains_key("open"))
        || qualified
            .as_ref()
            .is_some_and(|qualified| MANAGED_RESOURCES.contains(&qualified.as_str()))
    {
        return Some((
            Kind::Resource,
            qualified.unwrap_or_else(|| "open".to_string()),
            String::new(),
        ));
    }
    let (receiver, method) = raw.rsplit_once('.')?;
    if method == "acquire" && !receiver.is_empty() {
        let receiver = receiver.to_string();
        return Some((Kind::Lock, raw, receiver));
    }
    None
}

struct ManagedSets {
    managed: FxHashSet<String>,
    closed: FxHashSet<String>,
    cleaned: FxHashSet<String>,
    handed: FxHashSet<String>,
}

fn fn_sets(parsed: &ParsedFile, function: Node<'_>) -> ManagedSets {
    let nodes = owned_nodes(function, SCOPE_BREAKS);
    let calls: Vec<Node<'_>> = nodes.iter().copied().filter(|node| node.kind() == "call").collect();
    let mut closed = FxHashSet::default();
    for call in &calls {
        let callee = compact(parsed, call.child_by_field_name("function"));
        if let Some((receiver, method)) = callee.rsplit_once('.')
            && CLOSE_METHODS.contains(&method)
        {
            closed.insert(receiver.to_string());
        }
    }
    let mut cleaned = FxHashSet::default();
    for node in &nodes {
        if node.kind() != "finally_clause" {
            continue;
        }
        for call in owned_nodes(*node, SCOPE_BREAKS) {
            if call.kind() != "call" {
                continue;
            }
            let callee = compact(parsed, call.child_by_field_name("function"));
            if let Some((receiver, method)) = callee.rsplit_once('.')
                && FINALLY_METHODS.contains(&method)
            {
                cleaned.insert(receiver.to_string());
            }
        }
    }
    let mut handed = FxHashSet::default();
    for call in &calls {
        let Some(arguments) = call.child_by_field_name("arguments") else {
            continue;
        };
        let callee = compact(parsed, call.child_by_field_name("function"));
        let tail = callee.rsplit('.').next().unwrap_or("");
        if !tail.is_empty() && (tail.chars().next().is_some_and(char::is_uppercase) || tail.starts_with('_')) {
            handed.extend(direct_ids(parsed, arguments));
        }
    }
    ManagedSets {
        managed: nodes.into_iter().flat_map(|node| managed_names(parsed, node)).collect(),
        closed,
        cleaned,
        handed,
    }
}

fn is_managed(
    parsed: &ParsedFile,
    kind: Kind,
    label: &str,
    receiver: &str,
    call: Node<'_>,
    sets: &ManagedSets,
) -> bool {
    let local = call.parent().and_then(|parent| {
        (parent.kind() == "assignment")
            .then(|| parent.child_by_field_name("left"))
            .flatten()
            .filter(|left| left.kind() == "identifier")
    });
    let local_name = local.map(|local| parsed.node_text(local));
    match kind {
        Kind::Client => local_name.is_some_and(|name| sets.managed.contains(name) || sets.closed.contains(name)),
        Kind::Lock => {
            sets.cleaned.contains(receiver)
                || local_name.is_some_and(|name| sets.managed.contains(name) || sets.cleaned.contains(name))
        }
        Kind::Resource => local_name.is_some_and(|name| {
            sets.managed.contains(name)
                || sets.cleaned.contains(name)
                || (label == "subprocess.Popen" && sets.handed.contains(name))
        }),
    }
}

fn is_nonblocking_or_timed_acquire(parsed: &ParsedFile, call: Node<'_>) -> bool {
    let Some(arguments) = call.child_by_field_name("arguments") else {
        return false;
    };
    let values = named_children(arguments);
    let keywords = keyword_values(parsed, &values);
    if keywords.contains_key("timeout") {
        return true;
    }
    if unwrap_parens(keywords.get("blocking").copied()).is_some_and(|blocking| blocking.kind() == "false") {
        return true;
    }
    positional_arguments(&values)
        .first()
        .and_then(|first| unwrap_parens(Some(*first)))
        .is_some_and(|first| first.kind() == "false")
}

fn in_conditional_test(node: Node<'_>) -> bool {
    for ancestor in ancestors(node) {
        if SCOPE_BREAKS.contains(&ancestor.kind()) || ancestor.kind() == "block" {
            return false;
        }
        if CONDITIONAL_TESTS.contains(&ancestor.kind()) {
            return true;
        }
    }
    false
}

fn unmanaged_finding(parsed: &ParsedFile, call: Node<'_>, kind: Kind, label: &str) -> Finding {
    let (severity, fix) = if kind == Kind::Client {
        (Severity::Error, CLIENT_FIX)
    } else {
        (Severity::Warning, RESOURCE_FIX)
    };
    common::finding(
        parsed,
        CHECK_ID,
        line_of(call),
        severity,
        format!("opens '{label}()' without a context manager or close; {fix}"),
    )
}

fn python_managed_findings(parsed: &ParsedFile, bindings: &Bindings) -> Vec<Finding> {
    let mut by_function: FunctionCalls<'_> = Vec::new();
    for call in parsed.nodes_of(&["call"]) {
        let Some((kind, label, receiver)) = classify_call(parsed, call, bindings) else {
            continue;
        };
        if in_context_or_return(parsed, call) {
            continue;
        }
        if kind == Kind::Lock && is_nonblocking_or_timed_acquire(parsed, call) && in_conditional_test(call) {
            continue;
        }
        let scope = ancestors(call)
            .into_iter()
            .find(|parent| SCOPE_BREAKS.contains(&parent.kind()));
        let Some(scope) = scope.filter(|scope| scope.kind() == "function_definition") else {
            continue;
        };
        match by_function.iter_mut().find(|(function, _)| function.id() == scope.id()) {
            Some((_, calls)) => calls.push((call, kind, label, receiver)),
            None => by_function.push((scope, vec![(call, kind, label, receiver)])),
        }
    }
    let mut findings = Vec::new();
    for (function, calls) in by_function {
        let sets = fn_sets(parsed, function);
        for (call, kind, label, receiver) in calls {
            if !is_managed(parsed, kind, &label, &receiver, call, &sets) {
                findings.push(unmanaged_finding(parsed, call, kind, &label));
            }
        }
    }
    findings
}

pub fn check_transport_safety(parsed: &ParsedFile) -> Vec<Finding> {
    if !may_violate_transport_safety(parsed) {
        return Vec::new();
    }
    if parsed.language.is_script() {
        let message = format!("disables TLS certificate verification ('rejectUnauthorized: false'); {TLS_FIX}");
        return parsed
            .nodes_of(&["pair"])
            .into_iter()
            .filter(|pair| {
                text(parsed, pair.child_by_field_name("key")).trim_matches(['\'', '"']) == "rejectUnauthorized"
                    && pair
                        .child_by_field_name("value")
                        .is_some_and(|value| value.kind() == "false")
            })
            .map(|pair| common::finding(parsed, CHECK_ID, line_of(pair), Severity::Error, message.clone()))
            .collect();
    }
    if parsed.language != Language::Python {
        return Vec::new();
    }
    let bindings = common::python_bindings(parsed);
    let mut findings =
        if parsed.text.contains("False") && (parsed.text.contains("verify") || parsed.text.contains("ssl")) {
            python_tls_findings(parsed, &bindings)
        } else {
            Vec::new()
        };
    findings.extend(python_managed_findings(parsed, &bindings));
    findings
}

pub const CHECK: FileCheck = FileCheck {
    check_id: CHECK_ID,
    title: "Transport and Resource Safety",
    summary: "Disabled TLS verification (Python HTTP/TLS verify=False / ssl=False, JS/TS rejectUnauthorized: false), unmanaged Python HTTP clients (httpx.Client, httpx.AsyncClient, aiohttp.ClientSession), and bare open(), tempfile.NamedTemporaryFile(), subprocess.Popen(), or *.acquire() calls inside functions without a context manager, ExitStack, return/yield, attribute storage, or try...finally cleanup. Tests are exempt.",
    languages: CheckLanguages::All,
    run: check_transport_safety,
};

#[cfg(test)]
mod tests {
    use super::*;

    fn findings(path: &str, language: Language, source: &str) -> Vec<Finding> {
        check_transport_safety(&common::parse(path, language, source))
    }

    const BAD_RESOURCES: &str = "import subprocess\nimport tempfile\ndef bad_open(path: str) -> str:\n    handle = open(path)\n    return handle.read()\ndef bad_temp() -> str:\n    tmp = tempfile.NamedTemporaryFile()\n    return tmp.name\ndef bad_popen() -> object:\n    proc = subprocess.Popen(['ls'])\n    return proc.pid\ndef bad_lock(lock) -> None:\n    lock.acquire()\n    work()\n    lock.release()\n";

    const GOOD_RESOURCES: &str = "from contextlib import ExitStack\nimport subprocess\nimport tempfile\ndef good_all(path: str, lock, stack: ExitStack) -> object:\n    with open(path) as handle:\n        _ = handle.read()\n    tmp = stack.enter_context(tempfile.NamedTemporaryFile())\n    proc = subprocess.Popen(['ls'])\n    try:\n        lock.acquire()\n        try:\n            return tmp.name\n        finally:\n            lock.release()\n    finally:\n        proc.wait()\nclass Holder:\n    def __init__(self, path: str) -> None:\n        self.handle = open(path)\n";

    #[test]
    fn flags_disabled_tls_and_unmanaged_clients() {
        let source = "import httpx\ndef bad_client(url: str) -> object:\n    client = httpx.Client(verify=False)\n    response = client.get(url, timeout=5)\n    response.raise_for_status()\n    return response.json()\ndef good_client(url: str) -> object:\n    with httpx.Client() as client:\n        response = client.get(url, timeout=5)\n        response.raise_for_status()\n        return response.json()\n";
        let found = findings("services/http.py", Language::Python, source);
        assert_eq!(
            found
                .iter()
                .map(|finding| (finding.line, finding.severity))
                .collect::<Vec<_>>(),
            [(3, Severity::Error), (3, Severity::Error)]
        );
    }

    #[test]
    fn flags_typescript_reject_unauthorized_false() {
        let source = "export const tlsOptions = { rejectUnauthorized: false };\n";
        assert_eq!(
            findings("services/tls.ts", Language::TypeScript, source)
                .iter()
                .map(|finding| (finding.line, finding.severity))
                .collect::<Vec<_>>(),
            [(1, Severity::Error)]
        );
    }

    #[test]
    fn allows_exit_stack_and_exempts_cleanup_without_nested_duplicates() {
        let source = "from contextlib import AsyncExitStack\nimport httpx\ndef make_db_config() -> object:\n    return DatabaseConfig(host='localhost', ssl=False)\nasync def managed(stack: AsyncExitStack) -> object:\n    client = await stack.enter_async_context(httpx.AsyncClient())\n    return client\ndef outer() -> object:\n    def inner() -> object:\n        client = httpx.Client()\n        return client.base_url\n    return inner()\n";
        assert_eq!(
            findings("services/managed.py", Language::Python, source)
                .iter()
                .map(|finding| finding.line)
                .collect::<Vec<_>>(),
            [10]
        );
    }

    #[test]
    fn catches_leaks_in_unrelated_with_blocks_and_parenthesized_ssl() {
        let http_source = "import aiohttp\nimport httpx\ndef leak_inside_open() -> object:\n    with open('cfg.txt') as f:\n        client = httpx.Client()\n        return client.base_url\ndef bad_ssl() -> object:\n    return aiohttp.TCPConnector(ssl=(False))\n";
        let non_http = "def fetch_task(tasks) -> object:\n    return tasks.get(verify=False)\n";
        let mut found = findings("services/http_cases.py", Language::Python, http_source);
        found.extend(findings("services/tasks.py", Language::Python, non_http));
        let mut lines: Vec<usize> = found.iter().map(|finding| finding.line).collect();
        lines.sort_unstable();
        assert_eq!(lines, [5, 8]);
        assert!(found.iter().all(|finding| finding.severity == Severity::Error));
    }

    #[test]
    fn exempts_as_patterns_and_client_factories() {
        let source = "import httpx\nasync def managed_as() -> None:\n    client = httpx.AsyncClient()\n    async with client as c:\n        await c.get('https://example.com', timeout=5)\ndef factory_return() -> httpx.Client:\n    client = httpx.Client()\n    return client\nasync def factory_yield():\n    client = httpx.AsyncClient()\n    yield client\nasync def factory_stack(stack) -> None:\n    client = httpx.AsyncClient()\n    await stack.enter_async_context(client)\ndef factory_state(app) -> None:\n    client = httpx.AsyncClient()\n    app.state.client = client\n";
        assert!(findings("services/factories.py", Language::Python, source).is_empty());
    }

    #[test]
    fn flags_unmanaged_resources_and_exempts_managed_patterns() {
        let mut found = findings("services/bad_res.py", Language::Python, BAD_RESOURCES);
        found.extend(findings("services/good_res.py", Language::Python, GOOD_RESOURCES));
        assert_eq!(
            found
                .iter()
                .map(|finding| (finding.line, finding.severity))
                .collect::<Vec<_>>(),
            [
                (4, Severity::Warning),
                (7, Severity::Warning),
                (10, Severity::Warning),
                (13, Severity::Warning)
            ]
        );
    }

    #[test]
    fn exempts_nonblocking_and_timed_acquire_in_conditional_tests() {
        let source = "class Pool:\n    def try_work(self, lock) -> int:\n        if not self._capacity.acquire(blocking=False):\n            return 0\n        if lock.acquire(False):\n            pass\n        while lock.acquire(timeout=0.5):\n            break\n        taken = 1 if lock.acquire(blocking=False) else 0\n        return taken\n    def bad_acquire(self, lock) -> None:\n        if not lock.acquire():\n            return\n        lock.acquire(blocking=False)\n";
        assert_eq!(
            findings("services/pool.py", Language::Python, source)
                .iter()
                .map(|finding| (finding.line, finding.severity))
                .collect::<Vec<_>>(),
            [(12, Severity::Warning), (14, Severity::Warning)]
        );
    }

    #[test]
    fn tests_are_exempt() {
        let source =
            "import httpx\ndef test_client() -> object:\n    client = httpx.Client(verify=False)\n    return client\n";
        assert!(findings("tests/test_http.py", Language::Python, source).is_empty());
    }
}
