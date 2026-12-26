use super::{all_environment_reads, is_within};
use crate::clients::libraries::PYTHON_MODEL_CLIENTS;
use crate::clients::syntax::{import_bindings, qualified_callee};
use crate::syntax::calls::callee_of;
use crate::syntax::fields::{child_by_field_id, field_ids};
use crate::syntax::python_calls::keyword_values;
use crate::syntax::python_strings::is_constant_string;
use crate::syntax::{Language, ParsedFile, line_of, named_children};
use rustc_hash::FxHashMap;
use std::cell::OnceCell;
use tree_sitter::Node;
const PYTHON_ENV_READERS: &[&str] = &["os.getenv", "os.environ.get"];
const IMPLICIT_ENV_PY_CLIENTS: &[&str] = &[
    "openai.OpenAI",
    "openai.AsyncOpenAI",
    "anthropic.Anthropic",
    "anthropic.AsyncAnthropic",
    "mistralai.Mistral",
    "mistralai.client.Mistral",
    "cohere.Client",
    "cohere.ClientV2",
    "cohere.AsyncClient",
];
const PY_LOCAL_CLIENT_KWS: &[&str] = &["base_url", "http_client", "server_url", "client", "async_client"];
const API_KEY: &str = "api_key";
const ASSIGNMENT: &str = "assignment";
const CALL: &str = "call";
const IDENTIFIER: &str = "identifier";
const SUBSCRIPT: &str = "subscript";
const ENVIRON_OBJECT: &str = "os.environ";
fn python_key_name(parsed: &ParsedFile, node: Option<Node<'_>>) -> Option<String> {
    let node = node.filter(|node| is_constant_string(*node))?;
    Some(parsed.node_text(node).trim_matches(['\'', '"']).to_string())
}
fn subscript_key(parsed: &ParsedFile, value: Node<'_>, bindings: &FxHashMap<String, String>) -> (bool, Option<String>) {
    let container = value.child_by_field_name("value");
    let is_read = container.is_some_and(|container| {
        qualified_callee(parsed.node_text(container), bindings).as_deref() == Some(ENVIRON_OBJECT)
    });
    (is_read, python_key_name(parsed, value.child_by_field_name("subscript")))
}
fn call_key(parsed: &ParsedFile, value: Node<'_>, bindings: &FxHashMap<String, String>) -> (bool, Option<String>) {
    let Some(arguments) = value.child_by_field_name("arguments") else {
        return (false, None);
    };
    let callee = callee_of(&parsed.text, value);
    let is_read =
        qualified_callee(&callee, bindings).is_some_and(|qualified| PYTHON_ENV_READERS.contains(&qualified.as_str()));
    (
        is_read,
        python_key_name(parsed, named_children(arguments).first().copied()),
    )
}
fn identifier_reads<'a>(
    parsed: &'a ParsedFile,
    value: Node<'a>,
    bindings: &FxHashMap<String, String>,
    assigned: &OnceCell<FxHashMap<String, Vec<Node<'a>>>>,
) -> (bool, Option<String>) {
    let map = assigned.get_or_init(|| super::declared_values(parsed, ASSIGNMENT, "left", "right"));
    let reads: Vec<(bool, Option<String>)> = map
        .get(parsed.node_text(value))
        .map(|sources| {
            sources
                .iter()
                .filter(|source| parsed.kind_of(**source) != IDENTIFIER)
                .map(|source| read_python_key(parsed, *source, bindings, assigned))
                .collect()
        })
        .unwrap_or_default();
    all_environment_reads(&reads)
}
fn read_python_key<'a>(
    parsed: &'a ParsedFile,
    value: Node<'a>,
    bindings: &FxHashMap<String, String>,
    assigned: &OnceCell<FxHashMap<String, Vec<Node<'a>>>>,
) -> (bool, Option<String>) {
    match parsed.kind_of(value) {
        IDENTIFIER => identifier_reads(parsed, value, bindings, assigned),
        SUBSCRIPT => subscript_key(parsed, value, bindings),
        CALL => call_key(parsed, value, bindings),
        _ => (false, None),
    }
}
fn is_implicit_py_live_client(parsed: &ParsedFile, qualified: &str, arguments: Option<Node<'_>>) -> bool {
    if !IMPLICIT_ENV_PY_CLIENTS.contains(&qualified) {
        return false;
    }
    let arguments = arguments.map_or_else(Vec::new, named_children);
    if arguments
        .iter()
        .any(|argument| parsed.kind_of(*argument) != "keyword_argument")
    {
        return false;
    }
    let keywords = keyword_values(&parsed.text, &arguments);
    !keywords.contains_key(API_KEY) && !keywords.keys().any(|key| PY_LOCAL_CLIENT_KWS.contains(&key.as_str()))
}
pub(super) fn live_clients(parsed: &ParsedFile) -> Option<(usize, Option<String>)> {
    let bindings = import_bindings(parsed);
    let assigned = OnceCell::new();
    let args_field = field_ids(Language::Python).arguments;
    parsed.nodes_of(&[CALL]).into_iter().find_map(|call| {
        let callee = callee_of(&parsed.text, call);
        let qualified = qualified_callee(&callee, &bindings).unwrap_or_default();
        if !is_within(&qualified, PYTHON_MODEL_CLIENTS, '.') {
            return None;
        }
        let args = child_by_field_id(call, args_field);
        let key = args.and_then(|arguments| {
            keyword_values(&parsed.text, &named_children(arguments))
                .get(API_KEY)
                .copied()
        });
        let Some(key) = key else {
            return is_implicit_py_live_client(parsed, &qualified, args)
                .then_some(None)
                .map(|key| (line_of(call), key));
        };
        let (is_environment, name) = read_python_key(parsed, key, &bindings, &assigned);
        is_environment.then_some(name).map(|key| (line_of(call), key))
    })
}
