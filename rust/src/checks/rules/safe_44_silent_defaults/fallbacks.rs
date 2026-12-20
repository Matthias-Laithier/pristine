use tree_sitter::Node;

use super::operations::{expr_references_ident, input_identifier};
use crate::checks::core::rust_quality::unwrap_parens;
use crate::syntax::ParsedFile;

const LOG_MARKERS: &[&str] = &[
    "warn!",
    "error!",
    "debug!",
    "info!",
    "trace!",
    "eprintln!",
    "println!",
    "log::",
    "tracing::",
];
const EMPTY_FALLBACK_SUFFIXES: &[&str] = &["::default()", "::new()"];

pub(super) fn silent_sink_label(
    parsed: &ParsedFile,
    method: &str,
    args: Node<'_>,
    target: Node<'_>,
) -> Option<&'static str> {
    match method {
        "unwrap_or_default" if args.named_child_count() == 0 => Some(".unwrap_or_default()"),
        "unwrap_or" if args.named_child_count() == 1 => {
            let fallback = args.named_child(0)?;
            (!preserves_original_input(parsed, fallback, target) && unwrap_parens(fallback).kind() != "boolean_literal")
                .then_some(".unwrap_or(...)")
        }
        "unwrap_or_else" if args.named_child_count() == 1 => {
            let closure = args.named_child(0).filter(|n| n.kind() == "closure_expression")?;
            closure_silently_defaults(parsed, closure, target).then_some(".unwrap_or_else(|_| ...)")
        }
        _ => None,
    }
}

fn closure_silently_defaults(parsed: &ParsedFile, closure: Node<'_>, target: Node<'_>) -> bool {
    let Some(params) = closure.child_by_field_name("parameters") else {
        return false;
    };
    let param_text = parsed.node_text(params).trim().trim_matches('|').trim();
    if !param_text.is_empty() && !param_text.starts_with('_') {
        return false;
    }
    let Some(body) = closure.child_by_field_name("body") else {
        return false;
    };
    !preserves_original_input(parsed, body, target) && is_default_fallback_expr(parsed, unwrap_parens(body))
}

fn preserves_original_input(parsed: &ParsedFile, fallback: Node<'_>, target: Node<'_>) -> bool {
    input_identifier(parsed, target).is_some_and(|ident| expr_references_ident(parsed, fallback, ident))
}

pub(super) fn is_silent_err_arm(parsed: &ParsedFile, arm: Node<'_>) -> bool {
    let Some(pattern) = arm.child_by_field_name("pattern") else {
        return false;
    };
    if has_match_guard(pattern) {
        return false;
    }
    let pat_text: String = parsed
        .node_text(pattern)
        .chars()
        .filter(|ch| !ch.is_whitespace())
        .collect();
    if !pat_text.starts_with("Err(_") {
        return false;
    }
    let Some(value) = arm.child_by_field_name("value") else {
        return false;
    };
    is_default_fallback_expr(parsed, unwrap_parens(value))
}

fn has_match_guard(pattern: Node<'_>) -> bool {
    pattern.child_by_field_name("condition").is_some()
        || (0..pattern.child_count()).any(|index| pattern.child(index).is_some_and(|child| child.kind() == "if"))
}

fn is_default_fallback_expr(parsed: &ParsedFile, expr: Node<'_>) -> bool {
    let text = parsed.node_text(expr).trim();
    if has_log_marker(text) {
        return false;
    }
    match expr.kind() {
        "integer_literal" | "float_literal" | "string_literal" | "unit_expression" => true,
        "identifier" => text == "None",
        "block" => expr.named_child_count() == 0,
        "call_expression" => EMPTY_FALLBACK_SUFFIXES.iter().any(|suffix| text.ends_with(suffix)),
        _ => false,
    }
}

fn has_log_marker(text: &str) -> bool {
    LOG_MARKERS.iter().any(|marker| text.contains(marker))
}
