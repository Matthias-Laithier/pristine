use std::sync::LazyLock;

use aho_corasick::AhoCorasick;
use memchr::memmem;
use tree_sitter::Node;

use super::types::NumType;
use crate::checks::core::rust_quality::{method_call_parts, unwrap_parens};
use crate::syntax::ParsedFile;

static INT_TYPE_AC: LazyLock<Option<AhoCorasick>> = LazyLock::new(|| {
    AhoCorasick::new([
        "u8", "u16", "u32", "u64", "u128", "usize", "i8", "i16", "i32", "i64", "i128", "isize",
    ])
    .ok()
});

static EXTRACTOR_AC: LazyLock<Option<AhoCorasick>> =
    LazyLock::new(|| AhoCorasick::new(["as_i64", "as_integer", "as_u64", "as_f64", "as_float", "parse"]).ok());

static BOUNDARY_HINT_AC: LazyLock<Option<AhoCorasick>> = LazyLock::new(|| {
    AhoCorasick::new([
        "as_i64",
        "as_integer",
        "as_u64",
        "as_f64",
        "as_float",
        "parse",
        "decode_",
        "deserialize_",
        "from_json",
        "from_bytes",
        "from_wire",
        "from_header",
        "Json",
        "Query",
        "Path",
        "Form",
        "HeaderMap",
        "Request",
        "Payload",
        "Value",
        "Row",
    ])
    .ok()
});

const UNWRAP_METHODS: &[&str] = &["unwrap", "expect", "unwrap_or", "unwrap_or_default", "unwrap_or_else"];
const BOUNDARY_EXACT_TYPES: &[&str] = &[
    "Json",
    "Query",
    "Path",
    "Form",
    "HeaderMap",
    "Request",
    "HttpRequest",
    "PgRow",
    "SqliteRow",
    "Payload",
];
const BOUNDARY_QUALIFIED_TYPES: &[&str] = &[
    "serde_json::Value",
    "toml::Value",
    "serde_yaml::Value",
    "sqlx::Row",
    "rusqlite::Row",
    "axum::Json",
    "http::Request",
    "http::HeaderMap",
];
const BOUNDARY_FN_PREFIXES: &[&str] = &[
    "parse_",
    "decode_",
    "deserialize_",
    "from_json",
    "from_bytes",
    "from_wire",
    "from_header",
];

pub(super) fn has_file_cast_hint(bytes: &[u8]) -> bool {
    memmem::find(bytes, b"as").is_some()
        && INT_TYPE_AC.as_ref().is_none_or(|ac| ac.is_match(bytes))
        && BOUNDARY_HINT_AC.as_ref().is_none_or(|ac| ac.is_match(bytes))
}

pub(super) fn has_extractor_hint(bytes: &[u8]) -> bool {
    EXTRACTOR_AC.as_ref().is_none_or(|ac| ac.is_match(bytes))
}

pub(super) fn extractor_num_type(parsed: &ParsedFile, expr: Node<'_>) -> Option<NumType> {
    let expr = unwrap_value_wrappers(parsed, expr);
    let (_, method, _, type_args) = method_call_parts(parsed, expr)?;
    match method {
        "as_i64" | "as_integer" => Some(NumType::I64),
        "as_u64" => Some(NumType::U64),
        "as_f64" | "as_float" => Some(NumType::F64),
        "parse" => parse_turbofish_num(parsed.node_text(type_args?)),
        _ => None,
    }
}

fn parse_turbofish_num(text: &str) -> Option<NumType> {
    let trimmed = text.trim();
    let inner = trimmed
        .strip_prefix("::<")
        .or_else(|| trimmed.strip_prefix('<'))?
        .strip_suffix('>')?;
    NumType::parse(inner)
}

fn unwrap_value_wrappers<'a>(parsed: &'a ParsedFile, mut node: Node<'a>) -> Node<'a> {
    while let Some(next) = peel_wrapper_step(parsed, unwrap_parens(node)) {
        node = next;
    }
    unwrap_parens(node)
}

fn peel_wrapper_step<'a>(parsed: &'a ParsedFile, node: Node<'a>) -> Option<Node<'a>> {
    match node.kind() {
        "try_expression" => node.named_child(0),
        "call_expression" => {
            let (receiver, method, _, _) = method_call_parts(parsed, node)?;
            UNWRAP_METHODS.contains(&method).then_some(receiver)
        }
        _ => None,
    }
}

pub(super) fn is_boundary_function(parsed: &ParsedFile, func: Node<'_>) -> bool {
    let name_matches = func
        .child_by_field_name("name")
        .map(|n| parsed.node_text(n))
        .is_some_and(|name| BOUNDARY_FN_PREFIXES.iter().any(|prefix| name.starts_with(prefix)));
    if name_matches {
        return true;
    }
    func.child_by_field_name("parameters").is_some_and(|params| {
        crate::syntax::named_children(params)
            .into_iter()
            .filter_map(|param| parsed.text_of(param.child_by_field_name("type")))
            .any(has_boundary_type_token)
    })
}

fn has_boundary_type_token(params_text: &str) -> bool {
    params_text
        .split(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '_' || ch == ':'))
        .filter(|tok| !tok.is_empty())
        .any(|tok| BOUNDARY_EXACT_TYPES.contains(&tok) || BOUNDARY_QUALIFIED_TYPES.contains(&tok))
}
