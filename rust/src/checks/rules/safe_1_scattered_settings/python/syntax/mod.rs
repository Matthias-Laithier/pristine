use super::types::{NON_MAPPING_LITERALS, WRAPPER_RE};
use crate::checks::boundaries::data_flow::common::{
    matching_outer_parens, split_top_level, strip_outer_pairs, unwrap_parens,
};
use crate::checks::rules::safe_1_scattered_settings::shared::ancestors;
use crate::syntax::ParsedFile;
use tree_sitter::Node;

mod parameters;
mod patterns;

pub(crate) use parameters::{ParamScope, module_string_constants, param_env_level, param_infos, resolved_constant_key};
pub(crate) use patterns::{block_shadowed_names, bound_identifiers, is_locally_shadowed, with_bound_names};

fn depth_delta(_: &str, _: usize, ch: char) -> i32 {
    match ch {
        '[' | '(' | '{' => 1,
        ']' | ')' | '}' => -1,
        _ => 0,
    }
}

fn is_whole_quoted(text: &str) -> bool {
    if text.len() < 2 {
        return false;
    }
    let bytes = text.as_bytes();
    let first = bytes[0] as char;
    first == bytes[bytes.len() - 1] as char && matches!(first, '\'' | '"') && !text[1..text.len() - 1].contains(first)
}

fn unparen(text: &str) -> &str {
    strip_outer_pairs(text, |text| {
        matching_outer_parens(text, depth_delta) || is_whole_quoted(text)
    })
}

fn single_non_none(parts: Vec<&str>, fallback: &str) -> String {
    let non_none: Vec<&str> = parts
        .into_iter()
        .filter(|part| !part.is_empty() && unparen(part) != "None")
        .collect();
    if non_none.len() == 1 {
        non_none[0].to_string()
    } else {
        fallback.to_string()
    }
}

fn unwrap_wrapper(text: &str) -> String {
    let Some(captures) = WRAPPER_RE.as_ref().and_then(|regex| regex.captures(text)) else {
        return text.to_string();
    };
    let kind = captures.get(1).map(|found| found.as_str()).unwrap_or_default();
    let inner = captures.get(2).map(|found| found.as_str()).unwrap_or_default();
    if kind == "Optional" {
        return inner.to_string();
    }
    let parts = split_top_level(inner, ',', depth_delta);
    if kind == "Annotated" {
        return parts.first().map_or_else(|| text.to_string(), |part| part.to_string());
    }
    single_non_none(parts, text)
}

pub(crate) fn strip_optional(text: &str) -> String {
    let mut compact: String = text.split_whitespace().collect();
    loop {
        let unparenthesized = unparen(&compact);
        let stripped = single_non_none(split_top_level(unparenthesized, '|', depth_delta), unparenthesized);
        let unwrapped = unwrap_wrapper(&stripped);
        if unwrapped == compact {
            return compact;
        }
        compact = unwrapped;
    }
}

fn is_mapping_annotation(text: &str, bases: &[&str]) -> bool {
    let cleaned = strip_optional(text);
    let (base, bracket, rest) = match cleaned.split_once('[') {
        Some((head, rest)) => (
            head.rsplit('.').next().unwrap_or_default().to_string(),
            true,
            rest.to_string(),
        ),
        None => (
            cleaned.rsplit('.').next().unwrap_or_default().to_string(),
            false,
            String::new(),
        ),
    };
    if !bases.contains(&base.as_str()) {
        return false;
    }
    if !bracket {
        return true;
    }
    let Some(inner) = rest.strip_suffix(']') else {
        return false;
    };
    if base == "_Environ" {
        return matches!(inner, "str" | "bytes");
    }
    let parts = split_top_level(inner, ',', depth_delta);
    parts.len() == 2 && strip_optional(parts[0]) == "str" && strip_optional(parts[1]) == "str"
}

pub(crate) fn is_non_mapping_literal(node: Option<Node<'_>>) -> bool {
    unwrap_parens(node).is_some_and(|inner| NON_MAPPING_LITERALS.contains(&inner.kind()))
}

pub(crate) fn is_in_pytest_hook(parsed: &ParsedFile, node: Node<'_>) -> bool {
    parsed.text.contains("pytest_")
        && ancestors(node)
            .any(|scope| scope.kind() == "function_definition" && parsed.function_name(scope).starts_with("pytest_"))
}
