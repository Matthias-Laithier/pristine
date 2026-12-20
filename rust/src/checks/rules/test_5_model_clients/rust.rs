use super::CHECK_ID;
use crate::checks::testing::{rust_test_scope_ranges, walk_rust_test_scopes};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::parsing::compact_text;
use crate::syntax::{ParsedFile, line_of, named_children};
use rustc_hash::FxHashMap;
use tree_sitter::Node;

const CLIENT_MARKERS: &[&str] = &["async_openai", "anthropic", "mistralai"];
const LOCAL_MARKERS: &[&str] = &["127.0.0.1", "localhost", "mock_server.uri()"];
const LIVE_URLS: &[&str] = &[
    "https://api.openai.com",
    "https://api.anthropic.com",
    "https://api.mistral.ai",
    "https://generativelanguage.googleapis.com",
];
const REQUEST_METHODS: &[&str] = &["get", "post", "put", "patch", "delete", "request"];
const OPENAI_CONSTRUCTORS: &[&str] = &["async_openai::Client::new", "async_openai::Client::with_config"];
type Declarations<'a> = FxHashMap<String, Node<'a>>;

fn called_function(mut function: Node<'_>) -> Option<Node<'_>> {
    while function.kind() == "generic_function" {
        function = function.child_by_field_name("function")?;
    }
    Some(function)
}

fn call_function(call: Node<'_>) -> Option<Node<'_>> {
    called_function(call.child_by_field_name("function")?)
}

fn callee(parsed: &ParsedFile, call: Node<'_>) -> String {
    call_function(call)
        .map(|function| {
            compact_text(&parsed.text, Some(function))
                .trim_start_matches("::")
                .to_string()
        })
        .unwrap_or_default()
}

fn method_name<'a>(parsed: &'a ParsedFile, call: Node<'_>) -> Option<&'a str> {
    let function = call_function(call)?;
    match function.kind() {
        "field_expression" => parsed.text_of(function.child_by_field_name("field")),
        "scoped_identifier" => parsed.text_of(function.child_by_field_name("name")),
        "identifier" => Some(parsed.node_text(function)),
        _ => None,
    }
}

fn declaration<'a>(parsed: &'a ParsedFile, node: Node<'a>) -> Option<(String, Node<'a>)> {
    let name_field = if node.kind() == "let_declaration" {
        "pattern"
    } else {
        "name"
    };
    let name = node.child_by_field_name(name_field)?;
    let value = node.child_by_field_name("value")?;
    (name.kind() == "identifier").then(|| (parsed.node_text(name).to_string(), value))
}

fn declarations(parsed: &ParsedFile) -> Declarations<'_> {
    parsed
        .nodes_of(&["let_declaration", "const_item", "static_item"])
        .into_iter()
        .filter_map(|node| declaration(parsed, node))
        .collect()
}

fn value_mentions(
    parsed: &ParsedFile,
    value: Node<'_>,
    markers: &[&str],
    declared: &Declarations<'_>,
    depth: usize,
) -> bool {
    if value.kind() == "identifier" {
        return depth > 0
            && declared
                .get(parsed.node_text(value))
                .is_some_and(|source| value_mentions(parsed, *source, markers, declared, depth - 1));
    }
    markers.iter().any(|marker| parsed.node_text(value).contains(marker))
}

fn arguments_mention(parsed: &ParsedFile, call: Node<'_>, markers: &[&str], declared: &Declarations<'_>) -> bool {
    call.child_by_field_name("arguments").is_some_and(|arguments| {
        named_children(arguments)
            .into_iter()
            .any(|value| value_mentions(parsed, value, markers, declared, 2))
    })
}

fn mistral_constructor(callee: &str) -> bool {
    let Some(path) = callee.strip_prefix("mistralai::") else {
        return false;
    };
    let Some((client, method)) = path.rsplit_once("::") else {
        return false;
    };
    method == "new" && client.rsplit("::").next().is_some_and(|name| name.ends_with("Client"))
}

fn constructor_library(callee: &str) -> Option<&'static str> {
    if OPENAI_CONSTRUCTORS.contains(&callee) {
        return Some("async_openai");
    }
    if callee == "anthropic::Client::new" {
        return Some("anthropic");
    }
    mistral_constructor(callee).then_some("mistralai")
}

fn reqwest_call(parsed: &ParsedFile, call: Node<'_>, callee: &str, declared: &Declarations<'_>) -> bool {
    if !REQUEST_METHODS.contains(&method_name(parsed, call).unwrap_or("")) {
        return false;
    }
    if callee.contains("reqwest::") {
        return true;
    }
    let Some(receiver) = call_function(call).and_then(|function| function.child_by_field_name("value")) else {
        return false;
    };
    receiver.kind() == "identifier"
        && declared
            .get(parsed.node_text(receiver))
            .is_some_and(|value| compact_text(&parsed.text, Some(*value)).contains("reqwest::"))
}

fn live_call(parsed: &ParsedFile, call: Node<'_>, declared: &Declarations<'_>) -> Option<(usize, &'static str)> {
    let callee = callee(parsed, call);
    let library = constructor_library(&callee).or_else(|| {
        (reqwest_call(parsed, call, &callee, declared) && arguments_mention(parsed, call, LIVE_URLS, declared))
            .then_some("reqwest")
    })?;
    (!arguments_mention(parsed, call, LOCAL_MARKERS, declared)).then_some((line_of(call), library))
}

fn finding(parsed: &ParsedFile, line: usize, library: &str) -> Finding {
    let message = format!(
        "test calls a real model through {library}; replace the model with a fake that returns scripted outputs, and measure model quality with evals (make eval)"
    );
    Finding::code(parsed.path.clone(), line, CHECK_ID, Severity::Warning, message)
}

fn may_call_live_model(text: &str) -> bool {
    CLIENT_MARKERS.iter().any(|marker| text.contains(marker))
        || (text.contains("reqwest") && LIVE_URLS.iter().any(|url| text.contains(url)))
}

fn is_evals_path(parsed: &ParsedFile) -> bool {
    parsed
        .pure_path()
        .components()
        .any(|component| component.as_os_str() == std::ffi::OsStr::new("evals"))
}

pub(super) fn findings(parsed: &ParsedFile) -> Vec<Finding> {
    if !may_call_live_model(&parsed.text)
        || is_evals_path(parsed)
        || (!parsed.is_test && !parsed.text.contains("test") && !parsed.text.contains("quickcheck"))
    {
        return Vec::new();
    }
    let scope = rust_test_scope_ranges(parsed, true);
    if scope.is_empty() {
        return Vec::new();
    }
    let declared = declarations(parsed);
    let mut found = Vec::new();
    walk_rust_test_scopes(
        parsed,
        &scope,
        true,
        |_| false,
        |node| {
            if node.kind() == "call_expression"
                && let Some((line, library)) = live_call(parsed, node, &declared)
            {
                found.push(finding(parsed, line, library));
            }
            true
        },
    );
    found
}
