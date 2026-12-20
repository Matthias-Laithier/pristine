use std::sync::LazyLock;

use regex::Regex;
use rustc_hash::FxHashSet;
use tree_sitter::Node;

use crate::checks::boundaries::execution_a::common::{self, keyword_values, positional_arguments};
use crate::reports::findings::Severity;
use crate::syntax::calls::{BoundedCall, has_unknown_argument};
use crate::syntax::python_calls::{EXTERNAL_CALLS, HTTP_METHODS, KEYWORD_TIMEOUT};
use crate::syntax::{ParsedFile, named_children};

const INTERACTIVE_PROGRAM: &str = r#"\b(EDITOR|VISUAL|PAGER)\b|^["'](vi|vim|nvim|nano|emacs|less|more)["']$"#;
const URL_SOCKET_TIMEOUT: &str = r"[?&]socket_timeout=";
const OUTPUT_CAPTURE_KEYWORDS: &[&str] = &["capture_output", "stdout", "stderr"];
pub const HTTP_IMPORT_ROOTS: &[&str] = &["httpx", "requests", "aiohttp"];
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

pub static PYTHON_KNOWN_ROOTS: LazyLock<FxHashSet<&'static str>> = LazyLock::new(|| {
    EXTERNAL_CALLS
        .iter()
        .map(|(name, _)| name.split('.').next().unwrap_or(""))
        .chain(
            CLIENT_TIMEOUT_CALLS
                .iter()
                .map(|(name, _, _)| name.split('.').next().unwrap_or("")),
        )
        .collect()
});

static INTERACTIVE_LAUNCH: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(INTERACTIVE_PROGRAM).ok());
static URL_TIMEOUT: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(URL_SOCKET_TIMEOUT).ok());

pub fn client_spec(qualified: &str) -> Option<(&'static [&'static str], BoundedCall)> {
    CLIENT_TIMEOUT_CALLS
        .iter()
        .find(|(name, _, _)| *name == qualified)
        .map(|(_, bounds, call)| (*bounds, *call))
}

pub fn is_httpx_call(qualified: &str) -> bool {
    matches!(qualified, "httpx.Client" | "httpx.AsyncClient")
        || qualified
            .strip_prefix("httpx.")
            .is_some_and(|rest| HTTP_METHODS.contains(&rest))
}

pub fn is_http_receiver(callee: &str) -> bool {
    let receiver = callee.rsplit('.').nth(1).unwrap_or("").to_ascii_lowercase();
    HTTP_RECEIVERS.contains(&receiver.as_str())
        || HTTP_RECEIVER_SUFFIXES.iter().any(|suffix| receiver.ends_with(suffix))
}

pub fn is_interactive_launch(parsed: &ParsedFile, qualified: &str, arguments: &[Node<'_>]) -> bool {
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
    !has_capture
        && INTERACTIVE_LAUNCH
            .as_ref()
            .is_some_and(|pattern| pattern.is_match(program))
}

pub fn has_external_bound(parsed: &ParsedFile, arguments: &[Node<'_>], call: BoundedCall) -> bool {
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
    URL_TIMEOUT
        .as_ref()
        .is_some_and(|pattern| pattern.is_match(parsed.node_text(url)))
}

pub fn has_any_bound(parsed: &ParsedFile, qualified: &str, arguments: &[Node<'_>], bounds: &[&str]) -> bool {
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
