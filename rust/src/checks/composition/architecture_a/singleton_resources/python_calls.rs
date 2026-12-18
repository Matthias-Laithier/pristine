use super::super::common::{dotted_name, python_string_value};
use super::file_facts::{
    Bindings, Facts, PACKED_LINE, class_facts, collect_bindings, is_eligible, local_class_names, nfkc_ascii, qualify,
    upsert_min,
};
use crate::imports::edges::SourceFile;
use crate::imports::python_statements::parse_python_ast;
use crate::syntax::named_children;
use crate::syntax::node_text;
use crate::syntax::parsing::subtree_nodes;
use rustc_hash::{FxHashMap, FxHashSet};
use tree_sitter::{Node, Tree};
const BOTO3_CLIENT: &str = "boto3.client";
const SINGLETON_FACTORIES: &[&str] = string_list![
    "sqlalchemy.create_engine" =>, "sqlalchemy.ext.asyncio.create_async_engine" =>, "asyncpg.create_pool" =>, "redis.Redis" =>, "psycopg_pool.ConnectionPool" =>,
    "psycopg_pool.AsyncConnectionPool" =>, "pymongo.MongoClient" =>, "redis.from_url" =>, "motor.motor_asyncio.AsyncIOMotorClient" =>, "redis.ConnectionPool" =>,
    "redis.asyncio.Redis" =>, "httpx.AsyncClient" =>, "redis.asyncio.from_url" =>, "httpx.Client" =>, "aiohttp.ClientSession" =>,
    "requests.Session" =>, "openai.OpenAI" =>, "openai.AsyncOpenAI" =>, "anthropic.Anthropic" =>, "anthropic.AsyncAnthropic" =>,
    "mistralai.Mistral" =>, "boto3.Session" =>, "boto3.client" =>, "qdrant_client.QdrantClient" =>, "qdrant_client.AsyncQdrantClient" =>,
];
const FACTORY_ALIASES: &[(&str, &str)] = &[
    ("redis.Redis.from_url", "redis.from_url"),
    ("redis.asyncio.Redis.from_url", "redis.asyncio.from_url"),
];
fn factory_alias(canonical: String) -> String {
    let alias = FACTORY_ALIASES
        .iter()
        .find(|(original, _)| *original == canonical.as_str());
    alias.map_or(canonical, |(_, replacement)| (*replacement).to_string())
}
fn keyword_service<'a>(text: &str, child: Node<'a>) -> Option<Node<'a>> {
    if child.kind() != "keyword_argument"
        || !child
            .child_by_field_name("name")
            .is_some_and(|name| node_text(text, name) == "service_name")
    {
        return None;
    }
    child.child_by_field_name("value")
}
fn boto_service(text: &str, call: Node<'_>) -> Option<String> {
    let arguments = call.child_by_field_name("arguments")?;
    let children = named_children(arguments);
    children
        .iter()
        .find(|child| child.kind() != "keyword_argument")
        .into_iter()
        .copied()
        .chain(children.iter().filter_map(|child| keyword_service(text, *child)))
        .find_map(|candidate| python_string_value(text, candidate))
}
fn factory_key(text: &str, call: Node<'_>, canonical: Option<String>) -> Option<String> {
    let canonical = factory_alias(canonical?);
    if canonical == BOTO3_CLIENT {
        let service = boto_service(text, call)?;
        return Some(format!("{BOTO3_CLIENT}(\"{service}\")"));
    }
    SINGLETON_FACTORIES.contains(&canonical.as_str()).then_some(canonical)
}
fn setting_call(
    callee: &str,
    bindings: &FxHashMap<String, String>,
    imported: &FxHashMap<String, String>,
    local: &FxHashSet<&str>,
) -> Option<String> {
    let Some((head, tail)) = callee.rsplit_once('.') else {
        let base = imported.get(callee).map_or(callee, String::as_str);
        let local_marker = if local.contains(callee) { callee } else { "" };
        return Some(format!("{base}:{local_marker}"));
    };
    let root_name = head.split('.').next().unwrap_or(head);
    (bindings.contains_key(root_name) || imported.contains_key(root_name)).then(|| format!("{tail}:"))
}
fn call_labels(
    text: &str,
    node: Node<'_>,
    bindings: &Bindings<'_>,
    local: &FxHashSet<&str>,
) -> (Option<String>, Option<String>) {
    let Some(function) = node.child_by_field_name("function") else {
        return (None, None);
    };
    let Some(callee) = dotted_name(text, function) else {
        return (None, None);
    };
    let canonical = qualify(&callee, &bindings.bindings);
    let factory = factory_key(text, node, canonical.clone());
    if factory.is_some() || canonical.as_deref() == Some(BOTO3_CLIENT) {
        return (factory, None);
    }
    (
        None,
        setting_call(&callee, &bindings.bindings, &bindings.imported, local),
    )
}
fn call_facts(text: &str, root: Node<'_>, bindings: &Bindings<'_>, local: &FxHashSet<&str>) -> Facts {
    let mut calls = Vec::new();
    let mut settings = Vec::new();
    for node in subtree_nodes(root) {
        if node.kind() != "call" {
            continue;
        }
        let line = node.start_position().row + 1;
        let (factory, setting) = call_labels(text, node, bindings, local);
        if let Some(key) = factory {
            upsert_min(&mut calls, key, line);
            continue;
        }
        if let Some(label) = setting {
            upsert_min(&mut settings, label, line);
        }
    }
    if !settings.is_empty() {
        let packed = settings
            .iter()
            .map(|(label, line)| format!("{label}:{line}"))
            .collect::<Vec<_>>()
            .join("\n");
        calls.push((packed, PACKED_LINE));
    }
    calls
}
fn retain_direct_settings(text: &str, facts: &mut Facts) {
    if facts.is_empty() {
        return;
    }
    let normalized = nfkc_ascii(text);
    if !normalized.contains("pydantic_settings") || !normalized.contains("BaseSettings") {
        facts.retain(|(key, _)| !key.starts_with("D:"));
    }
}
pub fn extract_tree(tree: Option<&Tree>, text: &str) -> Facts {
    if !text.contains('(') {
        return Vec::new();
    }
    let Some(tree) = tree else {
        return Vec::new();
    };
    let root = tree.root_node();
    let mut collected = collect_bindings(text, root);
    if !text.contains("class ") {
        collected.classes.clear();
    }
    let mut facts = class_facts(text, &collected);
    retain_direct_settings(text, &mut facts);
    let local = local_class_names(text, &collected.classes);
    facts.extend(call_facts(text, root, &collected, &local));
    facts
}
pub fn parse_worker_facts(path: &str, source: &SourceFile) -> (String, Facts) {
    if !is_eligible(path) {
        return (path.to_string(), Vec::new());
    }
    let tree = parse_python_ast(source.text());
    (path.to_string(), extract_tree(tree.as_ref(), source.text()))
}
