use tree_sitter::Node;

use crate::checks::boundaries::backend::common::ParsedFile;
use crate::checks::boundaries::backend::rust_support::{RustBindings, call_arguments, function_node};

const DIESEL_CHAIN_HINTS: &[&str] = &[
    "::table",
    ".filter(",
    ".find(",
    ".select(",
    ".order(",
    ".limit(",
    ".offset(",
    ".inner_join(",
    ".left_join(",
    ".into_boxed(",
    ".values(",
    ".set(",
    "sql_query(",
];

pub(super) fn is_diesel_query(
    parsed: &ParsedFile,
    call: Node<'_>,
    raw: &str,
    method_name: Option<&str>,
    bindings: &RustBindings,
) -> bool {
    if bindings.matches_any(raw, &["diesel::sql_query"]) {
        return true;
    }
    let Some(name) = method_name else {
        return false;
    };
    let args = call_arguments(call);
    let Some(&first) = args.first() else {
        return false;
    };
    if matches!(name, "get_result" | "get_results") {
        return true;
    }
    matches!(name, "load" | "first") && is_diesel_load_or_first(parsed, call, first)
}

fn is_diesel_load_or_first(parsed: &ParsedFile, call: Node<'_>, first: Node<'_>) -> bool {
    let arg_text = parsed.node_text(first).trim_start();
    if arg_text.contains("Ordering::") {
        return false;
    }
    arg_text.starts_with("&mut") || diesel_chain_receiver(parsed, call)
}

fn diesel_chain_receiver(parsed: &ParsedFile, call: Node<'_>) -> bool {
    function_node(call)
        .and_then(|function| function.child_by_field_name("value"))
        .map(|receiver| parsed.node_text(receiver))
        .is_some_and(|receiver| DIESEL_CHAIN_HINTS.iter().any(|hint| receiver.contains(hint)))
}
