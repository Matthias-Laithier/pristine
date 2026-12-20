use super::super::common::{dotted_name, python_string_value};
use super::file_facts::{Facts, PACKED_LINE, class_facts, is_eligible, local_class_names, nfkc_ascii, upsert_min};
use super::python_bindings::{
    Bindings, collect_bindings, collect_bindings_from_parsed, may_have_factory, setting_pair,
};
use crate::imports::edges::SourceFile;
use crate::imports::python_statements::parse_python_ast;
use crate::syntax::parsing::subtree_nodes;
use crate::syntax::{ParsedFile, named_children, node_text};
use rustc_hash::{FxHashMap, FxHashSet};
use std::fmt::Write;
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
enum FactoryOutcome {
    Hit(String),
    SkipBoto,
    Miss,
}
fn factory_outcome(text: &str, call: Node<'_>, function: Node<'_>, bindings: &Bindings<'_>) -> FactoryOutcome {
    let Some(callee) = dotted_name(text, function) else {
        return FactoryOutcome::Miss;
    };
    let canonical = bindings.qualify(&callee);
    if let Some(key) = factory_key(text, call, canonical.clone()) {
        return FactoryOutcome::Hit(key);
    }
    if canonical.as_deref() == Some(BOTO3_CLIENT) {
        return FactoryOutcome::SkipBoto;
    }
    FactoryOutcome::Miss
}
fn pack_settings(settings: &FxHashMap<(&str, &str), usize>) -> String {
    let mut packed = String::with_capacity(settings.len() * 16);
    for (index, ((base, marker), line)) in settings.iter().enumerate() {
        if index > 0 {
            packed.push('\n');
        }
        let _ = write!(packed, "{base}:{marker}:{line}");
    }
    packed
}
fn record_call<'a>(
    text: &'a str,
    node: Node<'_>,
    bindings: &Bindings<'a>,
    local: &FxHashSet<&str>,
    check_factory: bool,
    calls: &mut Facts,
    settings: &mut FxHashMap<(&'a str, &'a str), usize>,
) {
    let Some(function) = node.child_by_field_name("function") else {
        return;
    };
    let line = node.start_position().row + 1;
    if check_factory {
        match factory_outcome(text, node, function, bindings) {
            FactoryOutcome::Hit(key) => {
                upsert_min(calls, key, line);
                return;
            }
            FactoryOutcome::SkipBoto => return,
            FactoryOutcome::Miss => {}
        }
    }
    if let Some(pair) = setting_pair(text, function, bindings, local) {
        settings
            .entry(pair)
            .and_modify(|existing| *existing = (*existing).min(line))
            .or_insert(line);
    }
}
fn call_facts_from_nodes(
    text: &str,
    nodes: &[Node<'_>],
    bindings: &Bindings<'_>,
    local: &FxHashSet<&str>,
    check_factory: bool,
) -> Facts {
    let mut calls = Vec::new();
    let mut settings = FxHashMap::default();
    for &node in nodes {
        record_call(text, node, bindings, local, check_factory, &mut calls, &mut settings);
    }
    if !settings.is_empty() {
        calls.push((pack_settings(&settings), PACKED_LINE));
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
pub fn extract_parsed(parsed: &ParsedFile) -> Facts {
    if !parsed.text.contains('(') {
        return Vec::new();
    }
    let collected = collect_bindings_from_parsed(parsed);
    let mut facts = class_facts(&parsed.text, &collected);
    retain_direct_settings(&parsed.text, &mut facts);
    let local = local_class_names(&parsed.text, &collected.classes);
    let calls = parsed.nodes_of(&["call"]);
    let check_factory = may_have_factory(&parsed.text);
    facts.extend(call_facts_from_nodes(
        &parsed.text,
        &calls,
        &collected,
        &local,
        check_factory,
    ));
    facts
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
    let calls: Vec<Node<'_>> = subtree_nodes(root).into_iter().filter(|n| n.kind() == "call").collect();
    let check_factory = may_have_factory(text);
    facts.extend(call_facts_from_nodes(text, &calls, &collected, &local, check_factory));
    facts
}
pub fn parse_worker_facts(path: &str, source: &SourceFile) -> (String, Facts) {
    if !is_eligible(path) {
        return (path.to_string(), Vec::new());
    }
    let tree = parse_python_ast(source.text());
    (path.to_string(), extract_tree(tree.as_ref(), source.text()))
}
