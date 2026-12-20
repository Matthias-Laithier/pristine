use tree_sitter::Node;

use super::BASE_SECRET_WORDS;
use crate::checks::boundaries::data_flow::common::has_unnamed_operator;
use crate::syntax::{ParsedFile, named_children};

pub(super) const SAFE_SNAKE_PREFIXES: &[&str] = &["has_", "is_", "redact_", "mask_", "sanitize_", "scrub_", "hash_"];
pub(super) const SAFE_CAMEL_PREFIXES: &[&str] = &["has", "is", "redact", "mask", "sanitize", "scrub", "hash"];
pub(super) const SAFE_WRAPPERS: &[&str] = &["len", "bool", "type", "Boolean"];
pub(super) const SAFE_METADATA_ATTRS: &[&str] = &["name", "id", "arn", "key_id", "keyId", "length"];
pub(super) const ENV_DUMP_METHODS: &[&str] = &["copy", "items", "values", "toString", "valueOf"];
const DEFERRED_KINDS: &[&str] = &[
    "lambda",
    "arrow_function",
    "function_expression",
    "function_declaration",
    "function_definition",
];
const SAFE_COMPARISON_OPS: &[&str] = &["in", "not in", "is", "is not"];
const COMPACT_SECRET_WORDS: &[&str] = &[
    "apikey",
    "accesstoken",
    "refreshtoken",
    "authtoken",
    "idtoken",
    "privatekey",
    "clientsecret",
    "bearertoken",
    "signingsecret",
    "webhooksecret",
];
const CAMEL_SECRET_SUFFIXES: &str = "Password Passwd Secret ApiKey AccessToken RefreshToken AuthToken IdToken \
                                     PrivateKey ClientSecret BearerToken SigningSecret WebhookSecret Authorization";

pub(super) fn has_safe_prefix(name: &str) -> bool {
    let lowered = name.to_lowercase();
    if SAFE_SNAKE_PREFIXES.iter().any(|prefix| lowered.starts_with(prefix)) {
        return true;
    }
    SAFE_CAMEL_PREFIXES.iter().any(|prefix| {
        name.len() > prefix.len() && name.starts_with(prefix) && name.as_bytes()[prefix.len()].is_ascii_uppercase()
    })
}

pub(super) fn is_secret_identifier(name: &str) -> bool {
    if name.is_empty() || has_safe_prefix(name) {
        return false;
    }
    let lowered = name.to_lowercase();
    if BASE_SECRET_WORDS
        .iter()
        .chain(COMPACT_SECRET_WORDS)
        .any(|word| lowered == *word)
    {
        return true;
    }
    if BASE_SECRET_WORDS
        .iter()
        .chain(COMPACT_SECRET_WORDS)
        .any(|word| lowered.len() > word.len() && lowered.ends_with(&format!("_{word}")))
    {
        return true;
    }
    CAMEL_SECRET_SUFFIXES.split(' ').any(|suffix| name.ends_with(suffix))
}

pub(super) fn fast_callee(parsed: &ParsedFile, call: Node<'_>) -> String {
    let text = parsed.text_of(call.child_by_field_name("function")).unwrap_or("");
    text.split_whitespace().collect()
}

pub(super) fn string_literal(parsed: &ParsedFile, node: Option<Node<'_>>) -> Option<String> {
    let node = node.filter(|node| node.kind() == "string")?;
    if named_children(node).iter().any(|child| child.kind() == "interpolation") {
        return None;
    }
    Some(parsed.node_text(node).trim_matches(['"', '\'']).to_string())
}

pub(super) fn env_key_secret(parsed: &ParsedFile, node: Node<'_>, key_node: Option<Node<'_>>) -> Option<String> {
    let key = string_literal(parsed, key_node)?;
    is_secret_identifier(&key).then(|| parsed.text_of(Some(node)).unwrap_or(&key).to_string())
}

pub(super) fn is_env_dump(
    parsed: &ParsedFile,
    node: Node<'_>,
    env_name: &str,
    member_kind: &str,
    subscript_kind: &str,
    field_name: &str,
) -> bool {
    if parsed.text_of(Some(node)) != Some(env_name) {
        return false;
    }
    let Some(parent) = node.parent() else {
        return true;
    };
    if parent.kind() != member_kind && parent.kind() != subscript_kind {
        return true;
    }
    parent.kind() == member_kind
        && parsed
            .text_of(parent.child_by_field_name(field_name))
            .is_some_and(|name| ENV_DUMP_METHODS.contains(&name))
}

pub(super) fn member_secret(
    parsed: &ParsedFile,
    node: Node<'_>,
    env_name: &str,
    member_kind: &str,
    subscript_kind: &str,
    field_name: &str,
) -> Option<String> {
    if is_env_dump(parsed, node, env_name, member_kind, subscript_kind, field_name) {
        return Some(env_name.to_string());
    }
    let property = parsed.text_of(node.child_by_field_name(field_name)).unwrap_or("");
    is_secret_identifier(property).then(|| parsed.text_of(Some(node)).unwrap_or(property).to_string())
}

pub(super) fn identifier_secret(
    parsed: &ParsedFile,
    node: Node<'_>,
    parent_kind: &str,
    field_name: &str,
) -> Option<String> {
    let is_property = node
        .parent()
        .is_some_and(|parent| parent.kind() == parent_kind && parent.child_by_field_name(field_name) == Some(node));
    let name = if is_property {
        ""
    } else {
        parsed.text_of(Some(node)).unwrap_or("")
    };
    is_secret_identifier(name).then(|| name.to_string())
}

pub(super) fn metadata_attr(parsed: &ParsedFile, node: Node<'_>, field: &str) -> bool {
    parsed
        .text_of(node.child_by_field_name(field))
        .is_some_and(|name| SAFE_METADATA_ATTRS.contains(&name))
}

fn safe_typeof(parsed: &ParsedFile, node: Node<'_>) -> bool {
    node.child_count() > 0 && node.child(0).is_some_and(|child| parsed.node_text(child) == "typeof")
}

pub(super) fn is_safe_expr(parsed: &ParsedFile, node: Node<'_>) -> bool {
    match node.kind() {
        kind if DEFERRED_KINDS.contains(&kind) => true,
        "call" | "call_expression" => {
            let tail = parsed
                .text_of(node.child_by_field_name("function"))
                .unwrap_or("")
                .rsplit('.')
                .next()
                .unwrap_or("");
            SAFE_WRAPPERS.contains(&tail) || has_safe_prefix(tail)
        }
        "unary_expression" => safe_typeof(parsed, node),
        "comparison_operator" => has_unnamed_operator(node, SAFE_COMPARISON_OPS),
        "attribute" => metadata_attr(parsed, node, "attribute"),
        "member_expression" => metadata_attr(parsed, node, "property"),
        _ => false,
    }
}

fn expand_value<'a>(current: Node<'a>, pending: &mut Vec<Node<'a>>, values: &mut Vec<Node<'a>>) {
    if matches!(current.kind(), "keyword_argument" | "pair") {
        pending.extend(current.child_by_field_name("value"));
        return;
    }
    values.push(current);
    let mut children = named_children(current);
    children.reverse();
    pending.extend(children);
}

pub(super) fn iter_arg_values<'a>(parsed: &ParsedFile, arguments: Node<'a>) -> Vec<Node<'a>> {
    let mut pending: Vec<Node<'a>> = named_children(arguments);
    pending.reverse();
    let mut values = Vec::new();
    while let Some(current) = pending.pop() {
        if !is_safe_expr(parsed, current) {
            expand_value(current, &mut pending, &mut values);
        }
    }
    values
}
