//! SAFE-3: known external calls without a timeout or deadline.

use std::sync::LazyLock;

use regex::Regex;
use rustc_hash::FxHashSet;
use tree_sitter::Node;

use super::common::{self, Bindings, compact, compact_node, keyword_values, positional_arguments};
use crate::checks::definitions::{CheckLanguages, FileCheck};
use crate::clients::literals::string_content;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::calls::{BoundedCall, has_unknown_argument};
use crate::syntax::parsing::JSX_KINDS;
use crate::syntax::python_calls::{EXTERNAL_CALLS, HTTP_METHODS, KEYWORD_TIMEOUT};
use crate::syntax::{Language, ParsedFile, line_of, named_children};

const CHECK_ID: &str = "SAFE-3";

const INTERACTIVE_PROGRAM: &str = r#"\b(EDITOR|VISUAL|PAGER)\b|^["'](vi|vim|nvim|nano|emacs|less|more)["']$"#;
const URL_SOCKET_TIMEOUT: &str = r"[?&]socket_timeout=";
const OUTPUT_CAPTURE_KEYWORDS: &[&str] = &["capture_output", "stdout", "stderr"];
const HTTP_IMPORT_ROOTS: &[&str] = &["httpx", "requests", "aiohttp"];
const HTTP_RECEIVERS: &[&str] = &[
    "client",
    "http_client",
    "session",
    "http",
    "httpx",
    "requests",
    "aiohttp",
];
const HTTP_RECEIVER_SUFFIXES: &[&str] = &["_client", "_session"];
const REDIS_URL_CALLS: &[&str] = &[
    "redis.from_url",
    "redis.Redis.from_url",
    "redis.asyncio.from_url",
    "redis.asyncio.Redis.from_url",
];

const REDIS_TIMEOUT: BoundedCall = BoundedCall {
    bound: "socket_timeout",
    position: None,
    severity: Severity::Error,
    fix: "pass socket_timeout=<seconds> sized to the operation's latency budget",
};
const ASYNCPG_TIMEOUT: BoundedCall = BoundedCall {
    bound: "timeout",
    position: None,
    severity: Severity::Error,
    fix: "pass timeout=<seconds> or command_timeout=<seconds> sized to the operation's latency budget",
};

static CLIENT_TIMEOUT_CALLS: &[(&str, &[&str], BoundedCall)] = &[
    ("aiohttp.ClientSession", &["timeout"], KEYWORD_TIMEOUT),
    ("openai.OpenAI", &["timeout"], KEYWORD_TIMEOUT),
    ("openai.AsyncOpenAI", &["timeout"], KEYWORD_TIMEOUT),
    ("anthropic.Anthropic", &["timeout"], KEYWORD_TIMEOUT),
    ("anthropic.AsyncAnthropic", &["timeout"], KEYWORD_TIMEOUT),
    ("mistralai.Mistral", &["timeout", "timeout_ms"], KEYWORD_TIMEOUT),
    ("mistralai.client.Mistral", &["timeout", "timeout_ms"], KEYWORD_TIMEOUT),
    ("redis.Redis", &["socket_timeout", "connection_pool"], REDIS_TIMEOUT),
    ("redis.from_url", &["socket_timeout"], REDIS_TIMEOUT),
    ("redis.Redis.from_url", &["socket_timeout"], REDIS_TIMEOUT),
    (
        "redis.asyncio.Redis",
        &["socket_timeout", "connection_pool"],
        REDIS_TIMEOUT,
    ),
    ("redis.asyncio.from_url", &["socket_timeout"], REDIS_TIMEOUT),
    ("redis.asyncio.Redis.from_url", &["socket_timeout"], REDIS_TIMEOUT),
    ("asyncpg.create_pool", &["timeout", "command_timeout"], ASYNCPG_TIMEOUT),
    ("asyncpg.connect", &["timeout", "command_timeout"], ASYNCPG_TIMEOUT),
];

static PYTHON_KNOWN_ROOTS: LazyLock<FxHashSet<&'static str>> = LazyLock::new(|| {
    let mut roots = FxHashSet::default();
    for (name, _) in EXTERNAL_CALLS {
        roots.insert(name.split('.').next().unwrap_or(""));
    }
    for (name, _, _) in CLIENT_TIMEOUT_CALLS {
        roots.insert(name.split('.').next().unwrap_or(""));
    }
    roots
});

static INTERACTIVE_LAUNCH: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(INTERACTIVE_PROGRAM).expect("valid interactive program regex"));
static URL_TIMEOUT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(URL_SOCKET_TIMEOUT).expect("valid redis url timeout regex"));

const BROWSER_FRAMEWORKS: &[&str] = &[
    "react",
    "react-dom",
    "preact",
    "vue",
    "svelte",
    "solid-js",
    "@angular/core",
];
const BROWSER_ONLY_KEYS: &[&str] = &["credentials", "keepalive", "mode"];
const QUOTES: &[char] = &['\'', '"', '`'];
const AXIOS: &str = "axios";
const AXIOS_FIX: &str = "set timeout in the config, or call an axios.create({ timeout }) instance";
const AXIOS_DEFAULT_TIMEOUT: &str = "axios.defaults.timeout";
const FETCH_FIX: &str = "pass signal: AbortSignal.timeout(<ms>) in the options";

static SCRIPT_CALLS: &[(&str, BoundedCall)] = &[
    (
        "fetch",
        BoundedCall {
            bound: "signal",
            position: Some(1),
            severity: Severity::Warning,
            fix: FETCH_FIX,
        },
    ),
    (
        "axios.get",
        BoundedCall {
            bound: "timeout",
            position: Some(1),
            severity: Severity::Warning,
            fix: AXIOS_FIX,
        },
    ),
    (
        "axios.delete",
        BoundedCall {
            bound: "timeout",
            position: Some(1),
            severity: Severity::Warning,
            fix: AXIOS_FIX,
        },
    ),
    (
        "axios.head",
        BoundedCall {
            bound: "timeout",
            position: Some(1),
            severity: Severity::Warning,
            fix: AXIOS_FIX,
        },
    ),
    (
        "axios.options",
        BoundedCall {
            bound: "timeout",
            position: Some(1),
            severity: Severity::Warning,
            fix: AXIOS_FIX,
        },
    ),
    (
        "axios.post",
        BoundedCall {
            bound: "timeout",
            position: Some(2),
            severity: Severity::Warning,
            fix: AXIOS_FIX,
        },
    ),
    (
        "axios.put",
        BoundedCall {
            bound: "timeout",
            position: Some(2),
            severity: Severity::Warning,
            fix: AXIOS_FIX,
        },
    ),
    (
        "axios.patch",
        BoundedCall {
            bound: "timeout",
            position: Some(2),
            severity: Severity::Warning,
            fix: AXIOS_FIX,
        },
    ),
    (
        "axios.request",
        BoundedCall {
            bound: "timeout",
            position: Some(0),
            severity: Severity::Warning,
            fix: AXIOS_FIX,
        },
    ),
];

#[inline]
fn client_spec(qualified: &str) -> Option<(&'static [&'static str], BoundedCall)> {
    CLIENT_TIMEOUT_CALLS
        .iter()
        .find(|(name, _, _)| *name == qualified)
        .map(|(_, bounds, call)| (*bounds, *call))
}

fn is_httpx_call(qualified: &str) -> bool {
    qualified == "httpx.Client"
        || qualified == "httpx.AsyncClient"
        || qualified
            .strip_prefix("httpx.")
            .is_some_and(|rest| HTTP_METHODS.contains(&rest))
}

fn is_http_receiver(callee: &str) -> bool {
    let receiver = callee
        .rsplit_once('.')
        .and_then(|(rest, _)| rest.rsplit('.').next())
        .unwrap_or("")
        .to_ascii_lowercase();
    HTTP_RECEIVERS.contains(&receiver.as_str())
        || HTTP_RECEIVER_SUFFIXES.iter().any(|suffix| receiver.ends_with(suffix))
}

fn is_interactive_launch(parsed: &ParsedFile, qualified: &str, arguments: &[Node<'_>]) -> bool {
    if !qualified.starts_with("subprocess.") {
        return false;
    }
    let Some(command) = positional_arguments(arguments).into_iter().next() else {
        return false;
    };
    if command.kind() != "list" {
        return false;
    }
    let program = named_children(command)
        .first()
        .map(|node| parsed.node_text(*node))
        .unwrap_or("");
    let has_capture = keyword_values(parsed, arguments)
        .keys()
        .any(|name| OUTPUT_CAPTURE_KEYWORDS.contains(name));
    !has_capture && INTERACTIVE_LAUNCH.is_match(program)
}

fn has_external_bound(parsed: &ParsedFile, arguments: &[Node<'_>], call: BoundedCall) -> bool {
    let filtered: Vec<Node<'_>> = arguments
        .iter()
        .copied()
        .filter(|argument| argument.kind() != "comment")
        .collect();
    if let Some(bound) = keyword_values(parsed, &filtered).get(call.bound) {
        return !common::is_none_node(parsed, *bound);
    }
    let positional = positional_arguments(&filtered);
    if let Some(position) = call.position
        && positional.len() > position
    {
        return !common::is_none_node(parsed, positional[position]);
    }
    has_unknown_argument(&filtered)
}

fn has_redis_url_timeout(parsed: &ParsedFile, qualified: &str, arguments: &[Node<'_>]) -> bool {
    if !REDIS_URL_CALLS.contains(&qualified) {
        return false;
    }
    let positional = positional_arguments(arguments);
    let url = positional
        .first()
        .copied()
        .or_else(|| keyword_values(parsed, arguments).get("url").copied());
    let Some(url) = url else {
        return false;
    };
    if url.kind() != "string" || named_children(url).iter().any(|child| child.kind() == "interpolation") {
        return false;
    }
    URL_TIMEOUT.is_match(parsed.node_text(url))
}

fn has_any_bound(parsed: &ParsedFile, qualified: &str, arguments: &[Node<'_>], bounds: &[&str]) -> bool {
    let filtered: Vec<Node<'_>> = arguments
        .iter()
        .copied()
        .filter(|argument| argument.kind() != "comment")
        .collect();
    let values = keyword_values(parsed, &filtered);
    let provided: Vec<Node<'_>> = bounds.iter().filter_map(|name| values.get(name).copied()).collect();
    if !provided.is_empty() {
        return provided.iter().all(|value| !common::is_none_node(parsed, *value));
    }
    has_redis_url_timeout(parsed, qualified, &filtered) || has_unknown_argument(&filtered)
}

fn has_explicit_none_timeout(
    parsed: &ParsedFile,
    callee: &str,
    qualified: &str,
    arguments: &[Node<'_>],
    has_http_import: bool,
) -> bool {
    let is_httpx = is_httpx_call(qualified);
    let is_client_method = callee.contains('.')
        && HTTP_METHODS.contains(&common::tail(callee))
        && (has_http_import || is_http_receiver(callee));
    if !is_httpx && !is_client_method {
        return false;
    }
    keyword_values(parsed, arguments)
        .get("timeout")
        .is_some_and(|value| common::is_none_node(parsed, *value))
}

fn violation(
    parsed: &ParsedFile,
    node: Node<'_>,
    callee: &str,
    qualified: &str,
    arguments: &[Node<'_>],
    has_http_import: bool,
    check_none_timeout: bool,
) -> Option<Finding> {
    if let Some(call) = crate::syntax::python_calls::external_call(qualified) {
        let missing =
            !has_external_bound(parsed, arguments, call) && !is_interactive_launch(parsed, qualified, arguments);
        return missing.then(|| {
            common::finding(
                parsed,
                CHECK_ID,
                line_of(node),
                call.severity,
                format!("'{callee}' runs without a timeout or deadline; {}", call.fix),
            )
        });
    }
    if let Some((bounds, bounded_call)) = client_spec(qualified) {
        if has_any_bound(parsed, qualified, arguments, bounds) {
            return None;
        }
        return Some(common::finding(
            parsed,
            CHECK_ID,
            line_of(node),
            bounded_call.severity,
            format!("'{callee}' runs without a timeout or deadline; {}", bounded_call.fix),
        ));
    }
    if check_none_timeout
        && !arguments.is_empty()
        && has_explicit_none_timeout(parsed, callee, qualified, arguments, has_http_import)
    {
        return Some(common::finding(
            parsed,
            CHECK_ID,
            line_of(node),
            KEYWORD_TIMEOUT.severity,
            format!("'{callee}' runs without a timeout or deadline; {}", KEYWORD_TIMEOUT.fix),
        ));
    }
    None
}

fn scan_python(parsed: &ParsedFile) -> Vec<Finding> {
    let bindings: Bindings = common::python_bindings(parsed);
    let roots: FxHashSet<&str> = bindings
        .values()
        .map(|target| target.split('.').next().unwrap_or(""))
        .collect();
    let check_none_timeout = parsed.text.contains("timeout") && parsed.text.contains("None");
    if !check_none_timeout && !roots.iter().any(|root| PYTHON_KNOWN_ROOTS.contains(root)) {
        return Vec::new();
    }
    let has_http_import = roots.iter().any(|root| HTTP_IMPORT_ROOTS.contains(root));
    let known_bindings: Bindings = bindings
        .iter()
        .filter(|(_, target)| {
            let root = target.split('.').next().unwrap_or("");
            PYTHON_KNOWN_ROOTS.contains(root) || (check_none_timeout && root == "httpx")
        })
        .map(|(name, target)| (name.clone(), target.clone()))
        .collect();
    let mut findings = Vec::new();
    for node in parsed.nodes_of(&["call"]) {
        let callee = compact(parsed, node.child_by_field_name("function"));
        let qualified = common::qualified(&callee, &known_bindings).unwrap_or_default();
        let none_candidate = check_none_timeout
            && (is_httpx_call(&qualified) || (callee.contains('.') && HTTP_METHODS.contains(&common::tail(&callee))));
        if crate::syntax::python_calls::external_call(&qualified).is_none()
            && client_spec(&qualified).is_none()
            && !none_candidate
        {
            continue;
        }
        let Some(arguments_node) = node.child_by_field_name("arguments") else {
            continue;
        };
        let arguments = named_children(arguments_node);
        if let Some(found) = violation(
            parsed,
            node,
            &callee,
            &qualified,
            &arguments,
            has_http_import,
            none_candidate,
        ) {
            findings.push(found);
        }
    }
    findings
}

fn is_browser_module(module: &str) -> bool {
    BROWSER_FRAMEWORKS.iter().any(|framework| {
        module
            .strip_prefix(framework)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
    })
}

fn is_require_browser(parsed: &ParsedFile, call: Node<'_>) -> bool {
    if common::text(parsed, call.child_by_field_name("function")) != "require" {
        return false;
    }
    let Some(arguments) = call.child_by_field_name("arguments") else {
        return false;
    };
    named_children(arguments)
        .first()
        .and_then(|argument| string_content(parsed, Some(*argument)))
        .is_some_and(|module| is_browser_module(&module))
}

fn is_browser_code(parsed: &ParsedFile) -> bool {
    let first = named_children(parsed.root())
        .into_iter()
        .find(|child| child.kind() != "comment");
    let directive = first.filter(|child| child.kind() == "expression_statement" && child.named_child_count() > 0);
    let directive = directive.and_then(|child| named_children(child).into_iter().next());
    if string_content(parsed, directive).as_deref() == Some("use client") || !parsed.nodes_of(JSX_KINDS).is_empty() {
        return true;
    }
    if parsed.nodes_of(&["import_statement"]).into_iter().any(|node| {
        string_content(parsed, node.child_by_field_name("source")).is_some_and(|module| is_browser_module(&module))
    }) {
        return true;
    }
    parsed.text.contains("require")
        && parsed
            .nodes_of(&["call_expression"])
            .into_iter()
            .any(|call| is_require_browser(parsed, call))
}

fn script_call(callee: &str, arguments: &[Node<'_>]) -> Option<BoundedCall> {
    if callee == AXIOS {
        let position = usize::from(arguments.first().is_some_and(|argument| argument.kind() != "object"));
        return Some(BoundedCall {
            bound: "timeout",
            position: Some(position),
            severity: Severity::Warning,
            fix: AXIOS_FIX,
        });
    }
    SCRIPT_CALLS
        .iter()
        .find(|(name, _)| *name == callee)
        .map(|(_, call)| *call)
}

fn lacks_bound(parsed: &ParsedFile, arguments: &[Node<'_>], call: BoundedCall) -> bool {
    let position = call.position.unwrap_or(0);
    let Some(config) = arguments.get(position).copied() else {
        return true;
    };
    if config.kind() != "object" {
        return false;
    }
    let keys: FxHashSet<String> = named_children(config)
        .into_iter()
        .filter(|child| child.kind() != "comment")
        .map(|child| {
            let holder = child.child_by_field_name("key").unwrap_or(child);
            parsed.node_text(holder).trim_matches(QUOTES).to_string()
        })
        .collect();
    !keys.contains(call.bound)
        && !keys.iter().any(|key| BROWSER_ONLY_KEYS.contains(&key.as_str()))
        && !keys.iter().any(|key| key.starts_with("..."))
}

fn scan_script(parsed: &ParsedFile) -> Vec<Finding> {
    if is_browser_code(parsed) {
        return Vec::new();
    }
    let has_axios_default = parsed.text.contains(AXIOS_DEFAULT_TIMEOUT);
    let mut findings = Vec::new();
    for node in parsed.nodes_of(&["call_expression"]) {
        let callee = compact_node(parsed, node.child_by_field_name("function").unwrap_or(node));
        if callee != AXIOS && !SCRIPT_CALLS.iter().any(|(name, _)| *name == callee) {
            continue;
        }
        if has_axios_default && (callee == AXIOS || callee.starts_with("axios.")) {
            continue;
        }
        let Some(arguments_node) = node.child_by_field_name("arguments") else {
            continue;
        };
        let arguments: Vec<Node<'_>> = named_children(arguments_node)
            .into_iter()
            .filter(|argument| argument.kind() != "comment")
            .collect();
        let unknown_or_relative = arguments.is_empty()
            || has_unknown_argument(&arguments)
            || common::text(parsed, arguments.first().copied())
                .trim_start_matches(QUOTES)
                .starts_with('/');
        if unknown_or_relative {
            continue;
        }
        let Some(call) = script_call(&callee, &arguments) else {
            continue;
        };
        if lacks_bound(parsed, &arguments, call) {
            findings.push(common::finding(
                parsed,
                CHECK_ID,
                line_of(node),
                call.severity,
                format!("'{callee}' runs without a timeout or deadline; {}", call.fix),
            ));
        }
    }
    findings
}

fn may_call_unbounded(parsed: &ParsedFile) -> bool {
    match parsed.language {
        Language::Python => {
            parsed.has_kind("call")
                && (parsed.has_kind("import_statement")
                    || parsed.has_kind("import_from_statement")
                    || parsed.text.contains("timeout"))
        }
        language if language.is_script() => {
            parsed.has_kind("call_expression") && (parsed.text.contains("fetch") || parsed.text.contains("axios"))
        }
        _ => false,
    }
}

pub fn check_unbounded_calls(parsed: &ParsedFile) -> Vec<Finding> {
    if !may_call_unbounded(parsed) {
        return Vec::new();
    }
    match parsed.language {
        Language::Python => scan_python(parsed),
        language if language.is_script() => scan_script(parsed),
        _ => Vec::new(),
    }
}

pub const CHECK: FileCheck = FileCheck {
    check_id: CHECK_ID,
    title: "Missing External Deadlines",
    summary: "Known external calls without a timeout: Python requests, subprocess, urlopen, socket, smtplib, aiohttp.ClientSession, openai/anthropic/mistralai clients, redis (socket_timeout), asyncpg (timeout/command_timeout), and explicit timeout=None on httpx or HTTP client methods; server-side JS/TS/JSX/TSX fetch without signal and axios without timeout.",
    languages: CheckLanguages::All,
    run: check_unbounded_calls,
};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::syntax::Language;

    fn findings(path: &str, language: Language, source: &str) -> Vec<Finding> {
        check_unbounded_calls(&common::parse(path, language, source))
    }

    fn lines(found: &[Finding]) -> Vec<(usize, Severity)> {
        found.iter().map(|finding| (finding.line, finding.severity)).collect()
    }

    #[test]
    fn python_calls_without_timeout_are_errors() {
        let source = "import requests\nimport httpx\nfrom subprocess import run\nfrom urllib.request import urlopen\nrequests.get(url)\nrequests.get(url, timeout=3)\nrequests.get(url, timeout=None)\nrequests.post(url, **options)\nrun([\"git\", \"status\"], check=True)\nurlopen(url, None)\nurlopen(url, None, 5)\nhttpx.get(url)\nsession.get(url)\n";
        let found = findings("sync.py", Language::Python, source);
        let expected = vec![
            (5, Severity::Error),
            (7, Severity::Error),
            (9, Severity::Error),
            (10, Severity::Error),
        ];
        assert_eq!(lines(&found), expected);
        assert_eq!(
            found[0].message,
            "'requests.get' runs without a timeout or deadline; pass timeout=<seconds> sized to the operation's latency budget"
        );
    }

    #[test]
    fn python_imports_resolve_aliases_and_nested_imports() {
        let source = "import requests as net, socket as socket_client\nfrom subprocess import run as launch\nfrom urllib.request import urlopen as open_url\nfrom .requests import get as ignored_relative\nfrom requests import *\ndef load():\n    import requests as nested\n    nested.get(url)\nlazy from subprocess import run as lazy_launch\nlazy import urllib.request as web\nimport urllib.request\nimport requests as overwritten\nimport json as overwritten\nnet.get(url)\nsocket_client.create_connection(address)\nlaunch([\"git\", \"status\"])\nopen_url(url)\nlazy_launch([\"git\", \"status\"])\nweb.urlopen(url)\nurllib.request.urlopen(url)\noverwritten.get(url)\nignored_relative(url)\nget(url)\n";
        let found = findings("bindings.py", Language::Python, source);
        let expected: Vec<(usize, Severity)> = [8, 14, 15, 16, 17, 18, 19, 20]
            .into_iter()
            .map(|line| (line, Severity::Error))
            .collect();
        assert_eq!(lines(&found), expected);
        assert_eq!(
            found[1].message,
            "'net.get' runs without a timeout or deadline; pass timeout=<seconds> sized to the operation's latency budget"
        );
    }

    #[test]
    fn server_side_fetch_and_axios_are_warnings() {
        let source = "import axios from \"axios\";\nawait fetch(url);\nawait fetch(url, { signal: AbortSignal.timeout(3000) });\nawait fetch(url, init);\nawait fetch(\"/api/orders\");\nawait fetch(url, { credentials: \"include\" });\nawait axios.post(url, order);\nawait axios.post(url, order, { timeout: 3000 });\nawait axios({ url });\n";
        let found = findings("scripts/sync.ts", Language::TypeScript, source);
        assert_eq!(
            lines(&found),
            [(2, Severity::Warning), (7, Severity::Warning), (9, Severity::Warning)]
        );
    }

    #[test]
    fn browser_markers_exempt_scripts() {
        for marker in [
            "\"use client\";\n",
            "import { useEffect } from \"react\";\n",
            "import { ref } from \"vue\";\n",
            "const orderBadge = <span>{order.number}</span>;\n",
        ] {
            let source =
                format!("{marker}import axios from \"axios\";\nawait fetch(url);\nawait axios.post(url, order);\n");
            assert!(findings("orders.tsx", Language::Tsx, &source).is_empty(), "{marker}");
        }
    }

    #[test]
    fn interactive_launches_on_the_terminal_are_exempt() {
        let source = "import os\nimport subprocess\nsubprocess.run([os.environ.get(\"EDITOR\", \"vi\"), path], check=False)\nsubprocess.run([\"less\", path])\nsubprocess.run([os.environ[\"EDITOR\"], path], capture_output=True)\n";
        assert_eq!(
            lines(&findings("editing.py", Language::Python, source)),
            [(5, Severity::Error)]
        );
    }

    #[test]
    fn explicit_none_timeouts_on_http_clients_are_errors() {
        let source = "import httpx\nhttpx.get(url)\nhttpx.Client()\nhttpx.AsyncClient()\nhttpx.get(url, timeout=None)\nhttpx.Client(timeout=None)\nhttpx.AsyncClient(timeout=None)\nclient.post(url, timeout=None)\nclient.post(url, timeout=5)\nclient.get(url)\n";
        let found = findings("http_clients.py", Language::Python, source);
        assert_eq!(
            lines(&found),
            [
                (5, Severity::Error),
                (6, Severity::Error),
                (7, Severity::Error),
                (8, Severity::Error)
            ]
        );
    }

    #[test]
    fn sdk_clients_redis_and_asyncpg_require_timeouts_unless_splatted() {
        let source = "import aiohttp\nimport anthropic\nimport asyncpg\nimport mistralai\nimport openai\nimport redis\nimport redis.asyncio\naiohttp.ClientSession()\naiohttp.ClientSession(timeout=aiohttp.ClientTimeout(total=10))\nopenai.OpenAI()\nopenai.AsyncOpenAI(timeout=30)\nanthropic.Anthropic()\nanthropic.AsyncAnthropic(**opts)\nmistralai.Mistral(api_key='k')\nmistralai.Mistral(api_key='k', timeout=30)\nredis.Redis(host='localhost')\nredis.from_url(url, socket_timeout=5)\nredis.asyncio.Redis(host='localhost')\nredis.asyncio.from_url(url)\nredis.asyncio.from_url(url, **opts)\nasyncpg.create_pool(dsn)\nasyncpg.create_pool(dsn, command_timeout=10)\nasyncpg.connect(dsn)\nasyncpg.connect(dsn, timeout=5)\n";
        let found = findings("clients.py", Language::Python, source);
        let expected: Vec<(usize, Severity)> = [8, 10, 12, 14, 16, 18, 19, 21, 23]
            .into_iter()
            .map(|line| (line, Severity::Error))
            .collect();
        assert_eq!(lines(&found), expected);
    }

    #[test]
    fn redis_url_timeout_and_positional_none_are_handled() {
        let py_source = "import socket\nfrom urllib.request import urlopen\nimport redis\nimport redis.asyncio\nredis.Redis(connection_pool=pool)\nredis.asyncio.Redis(connection_pool=pool)\nredis.from_url('redis://localhost:6379/0?socket_timeout=5')\nurlopen(url, None, None)\nsocket.create_connection(addr, None)\n";
        let non_http = "def take(queue):\n    return queue.get(timeout=None)\n";
        let found = findings("net.py", Language::Python, py_source);
        assert_eq!(lines(&found), [(8, Severity::Error), (9, Severity::Error)]);
        assert!(findings("queue_ops.py", Language::Python, non_http).is_empty());
    }

    #[test]
    fn axios_defaults_only_exempt_axios_calls() {
        let source = "import axios from \"axios\";\naxios.defaults.timeout = 5000;\nawait axios.get(url);\nawait fetch(url);\nawait fetch(url, /* options */ { method: 'POST' });\nawait fetch(url, // trailing comment\n);\n";
        assert_eq!(
            lines(&findings("net.ts", Language::TypeScript, source)),
            [(4, Severity::Warning), (5, Severity::Warning), (6, Severity::Warning)]
        );
    }
}
