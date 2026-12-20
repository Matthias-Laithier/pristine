use super::model::{
    INDEX_SIG_RE, NULLISH_TYPES, PROCESS_ENV_TYPES, RECORD_RE, RECORD_WRAPPER_RE, STRING_VAL_TOKENS, UNWRAP_EXPR_KINDS,
    static_captures,
};
use crate::checks::boundaries::data_flow::common::{
    first_non_comment_child, matching_outer_parens, script_string_literal, split_top_level, strip_outer_pairs,
    unwrap_nodes,
};
use crate::syntax::ParsedFile;
use tree_sitter::Node;

mod keys;
mod writes;

pub(crate) use keys::member_or_subscript_key;

pub(crate) fn delta_depth(text: &str, index: usize, ch: char) -> i32 {
    match ch {
        '<' | '{' | '[' | '(' => 1,
        '>' | '}' | ']' | ')' if !(ch == '>' && index > 0 && text.as_bytes()[index - 1] == b'=') => -1,
        _ => 0,
    }
}

pub(crate) fn ts_unparen(text: &str) -> &str {
    strip_outer_pairs(text, |text| matching_outer_parens(text, delta_depth))
}

pub(crate) fn strip_nullish_union(text: &str) -> String {
    let parts = split_top_level(text, '|', delta_depth);
    let non_null: Vec<&str> = parts
        .into_iter()
        .filter(|part| !part.is_empty() && !NULLISH_TYPES.contains(&ts_unparen(part)))
        .collect();
    if non_null.len() == 1 {
        non_null[0].to_string()
    } else {
        text.to_string()
    }
}

fn wrapper_inner(unwrapped: &str) -> String {
    static_captures(&RECORD_WRAPPER_RE, unwrapped).map_or_else(
        || unwrapped.to_string(),
        |captures| {
            captures
                .get(1)
                .map(|found| found.as_str().to_string())
                .unwrap_or_default()
        },
    )
}

pub(crate) fn unwrap_ts_type(raw: &str) -> String {
    let mut compact: String = raw.trim_start_matches(':').split_whitespace().collect();
    loop {
        let unwrapped = wrapper_inner(&strip_nullish_union(ts_unparen(&compact)));
        if unwrapped == compact {
            return compact;
        }
        compact = unwrapped;
    }
}

pub(crate) fn is_string_union(text: &str) -> bool {
    let parts: Vec<&str> = ts_unparen(text)
        .split('|')
        .filter(|part| !part.is_empty())
        .map(ts_unparen)
        .collect();
    !parts.is_empty() && parts.contains(&"string") && parts.iter().all(|part| STRING_VAL_TOKENS.contains(part))
}

pub(crate) fn is_process_env_type(raw: &str) -> bool {
    PROCESS_ENV_TYPES.contains(&unwrap_ts_type(raw).as_str())
}

pub(crate) fn is_js_env_annotation(raw: &str) -> bool {
    let compact = unwrap_ts_type(raw);
    PROCESS_ENV_TYPES.contains(&compact.as_str())
        || static_captures(&RECORD_RE, &compact)
            .is_some_and(|captures| captures.get(1).is_some_and(|inner| is_string_union(inner.as_str())))
        || static_captures(&INDEX_SIG_RE, &compact)
            .is_some_and(|captures| captures.get(1).is_some_and(|inner| is_string_union(inner.as_str())))
}

pub(crate) fn normalized_callee(parsed: &ParsedFile, node: Option<Node<'_>>) -> String {
    parsed
        .text_of(node)
        .unwrap_or_default()
        .split_whitespace()
        .collect::<String>()
        .replace("?.", ".")
}

pub(crate) fn member_or_index_name<'tree>(
    parsed: &ParsedFile,
    node: Node<'tree>,
) -> (Option<Node<'tree>>, Option<String>) {
    if node.kind() == "member_expression" {
        return (
            node.child_by_field_name("object"),
            parsed.text_of(node.child_by_field_name("property")).map(str::to_string),
        );
    }
    if node.kind() == "subscript_expression" {
        return (
            node.child_by_field_name("object"),
            script_string_literal(parsed, node.child_by_field_name("index")),
        );
    }
    (None, None)
}

pub(crate) fn unwrap_script_expr<'a>(node: Option<Node<'a>>) -> Option<Node<'a>> {
    unwrap_nodes(node, UNWRAP_EXPR_KINDS, first_non_comment_child, false)
}

pub(crate) fn property_key_name(parsed: &ParsedFile, key: Option<Node<'_>>) -> Option<String> {
    let key = key?;
    if key.kind() == "computed_property_name" {
        return script_string_literal(parsed, first_non_comment_child(key));
    }
    if key.kind() == "string" {
        script_string_literal(parsed, Some(key))
    } else {
        parsed.text_of(Some(key)).map(str::to_string)
    }
}
