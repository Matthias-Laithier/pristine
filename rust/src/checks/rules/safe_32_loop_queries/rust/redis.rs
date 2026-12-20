use rustc_hash::FxHashSet;
use tree_sitter::Node;

use crate::checks::boundaries::backend::common::ParsedFile;
use crate::checks::boundaries::backend::rust_support::{RustBindings, function_node};
use crate::syntax::parsing::subtree_nodes;

const REDIS_EXEC_METHODS: &[&str] = &["query_async", "exec_async"];
const REDIS_QUEUE_METHODS: &[&str] = &[
    "hget",
    "hgetall",
    "hset",
    "hmget",
    "sismember",
    "smembers",
    "zscore",
    "zrange",
    "set_ex",
    "pset_ex",
    "lrange",
];

pub(super) fn collect_redis_pipelines(parsed: &ParsedFile) -> FxHashSet<&str> {
    if !parsed.text.contains("pipe") && !parsed.text.contains("Pipeline") {
        return FxHashSet::default();
    }
    parsed
        .nodes_of(&["let_declaration"])
        .into_iter()
        .filter_map(|decl| pipeline_binding_name(parsed, decl))
        .collect()
}

pub(super) fn is_redis_query(
    parsed: &ParsedFile,
    call: Node<'_>,
    raw: &str,
    method_name: Option<&str>,
    bindings: &RustBindings,
    pipelines: &FxHashSet<&str>,
) -> bool {
    if bindings.matches_any(raw, &["redis::cmd"]) || method_name.is_some_and(|name| REDIS_EXEC_METHODS.contains(&name))
    {
        return true;
    }
    method_name.is_some_and(|name| REDIS_QUEUE_METHODS.contains(&name)) && !is_pipeline_call(parsed, call, pipelines)
}

fn pipeline_binding_name<'a>(parsed: &'a ParsedFile, decl: Node<'_>) -> Option<&'a str> {
    let value = decl.child_by_field_name("value")?;
    let text = parsed.node_text(value);
    if !text.contains("redis::pipe") && !text.contains("pipe()") && !text.contains("Pipeline::") {
        return None;
    }
    let pattern = decl.child_by_field_name("pattern")?;
    subtree_nodes(pattern)
        .into_iter()
        .find(|node| node.kind() == "identifier")
        .map(|node| parsed.node_text(node))
}

fn is_pipeline_call(parsed: &ParsedFile, call: Node<'_>, pipelines: &FxHashSet<&str>) -> bool {
    if pipelines.is_empty() {
        return false;
    }
    let Some(mut receiver) = function_node(call).and_then(|function| function.child_by_field_name("value")) else {
        return false;
    };
    while receiver.kind() == "call_expression" {
        let Some(inner) = function_node(receiver).and_then(|f| f.child_by_field_name("value")) else {
            break;
        };
        receiver = inner;
    }
    receiver.kind() == "identifier" && pipelines.contains(parsed.node_text(receiver))
}
