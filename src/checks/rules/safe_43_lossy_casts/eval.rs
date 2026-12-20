use tree_sitter::Node;

use super::bindings::extractor_num_type;
use super::scope::LexicalScopes;
use super::types::{NumType, is_lossy_int_cast};
use crate::checks::core::rust_quality::{method_call_parts, unwrap_parens};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::{ParsedFile, line_of};

const CHECK_ID: &str = "SAFE-43";

const BOUNDED_METHODS: &[&str] = &[
    "clamp",
    "min",
    "rem_euclid",
    "trailing_zeros",
    "leading_zeros",
    "count_ones",
];

pub(super) fn cast_finding(
    parsed: &ParsedFile,
    cast: Node<'_>,
    boundary_fn: bool,
    scopes: &LexicalScopes<'_>,
) -> Option<Finding> {
    let dst = NumType::parse(parsed.node_text(cast.child_by_field_name("type")?))?;
    let value = unwrap_parens(cast.child_by_field_name("value")?);
    if !dst.is_int() || is_bounded_or_literal(parsed, value) {
        return None;
    }
    let src = boundary_source_type(parsed, value, boundary_fn, scopes)?;
    if !is_lossy_int_cast(src, dst) {
        return None;
    }
    let message = cast_message(src, dst);
    Some(Finding::code(
        parsed.path.clone(),
        line_of(cast),
        CHECK_ID,
        Severity::Warning,
        message,
    ))
}

fn cast_message(src: NumType, dst: NumType) -> String {
    let (src_name, dst_name) = (src.as_str(), dst.as_str());
    let advice = if src.is_int() {
        format!("use `{dst_name}::try_from(...)` and reject out-of-range values")
    } else {
        "validate `is_finite()` and target range bounds before converting".to_string()
    };
    format!("lossy cast `{src_name} as {dst_name}` at external data boundary can silently truncate or wrap; {advice}")
}

fn boundary_source_type(
    parsed: &ParsedFile,
    expr: Node<'_>,
    boundary_fn: bool,
    scopes: &LexicalScopes<'_>,
) -> Option<NumType> {
    if let Some(extracted) = extractor_num_type(parsed, expr) {
        return Some(extracted);
    }
    if expr.kind() != "identifier" {
        return None;
    }
    let (num_type, from_extractor) = scopes.lookup(parsed.node_text(expr))?;
    (from_extractor || boundary_fn).then_some(num_type)
}

fn is_bounded_or_literal(parsed: &ParsedFile, expr: Node<'_>) -> bool {
    match expr.kind() {
        "integer_literal" | "float_literal" => true,
        "binary_expression" => expr
            .child_by_field_name("operator")
            .is_some_and(|op| matches!(parsed.node_text(op), "&" | "%" | ">>")),
        "call_expression" => {
            method_call_parts(parsed, expr).is_some_and(|(_, method, _, _)| BOUNDED_METHODS.contains(&method))
        }
        _ => false,
    }
}
