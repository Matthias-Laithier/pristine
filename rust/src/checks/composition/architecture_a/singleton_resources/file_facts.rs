//! Python singleton resource facts: heavyweight client construction sites and
//! pydantic-settings provider subclasses.

use rustc_hash::{FxHashMap, FxHashSet};
use tree_sitter::{Node, Tree};

use super::super::common::{dotted_name, nfkc_ascii, python_string_value};
use crate::files::path_roles::{PYTEST_CONFTEST, TEST_FILE_NAME, holds_test_material};
use crate::syntax::named_children;
use crate::syntax::node_text;
use crate::syntax::parsing::subtree_nodes;

pub const BOTO3_CLIENT: &str = "boto3.client";

/// Line sentinel for the packed settings-call row. Python uses `-1`; the Rust
/// outcome records store `usize`, so the maximum value marks the packed row.
pub const PACKED_LINE: usize = usize::MAX;

const SINGLETON_FACTORIES: &[&str] = &[
    "sqlalchemy.create_engine",
    "sqlalchemy.ext.asyncio.create_async_engine",
    "asyncpg.create_pool",
    "redis.Redis",
    "psycopg_pool.ConnectionPool",
    "psycopg_pool.AsyncConnectionPool",
    "pymongo.MongoClient",
    "redis.from_url",
    "motor.motor_asyncio.AsyncIOMotorClient",
    "redis.ConnectionPool",
    "redis.asyncio.Redis",
    "httpx.AsyncClient",
    "redis.asyncio.from_url",
    "httpx.Client",
    "aiohttp.ClientSession",
    "requests.Session",
    "openai.OpenAI",
    "openai.AsyncOpenAI",
    "anthropic.Anthropic",
    "anthropic.AsyncAnthropic",
    "mistralai.Mistral",
    "boto3.Session",
    BOTO3_CLIENT,
    "qdrant_client.QdrantClient",
    "qdrant_client.AsyncQdrantClient",
];
const FACTORY_ALIASES: &[(&str, &str)] = &[
    ("redis.Redis.from_url", "redis.from_url"),
    ("redis.asyncio.Redis.from_url", "redis.asyncio.from_url"),
];
const FACTORY_ROOTS: &[&str] = &[
    "aiohttp",
    "anthropic",
    "asyncpg",
    "boto3",
    "httpx",
    "mistralai",
    "motor",
    "openai",
    "psycopg_pool",
    "pymongo",
    "qdrant_client",
    "redis",
    "requests",
    "sqlalchemy",
];
const EXEMPT_DIRS: &[&str] = &["tests", "migrations", "alembic", "scripts"];

pub type Facts = Vec<(String, usize)>;

fn exempt(directory: &str) -> bool {
    directory.split('/').any(|part| {
        let lowered = part.to_lowercase();
        EXEMPT_DIRS.contains(&lowered.as_str()) || holds_test_material(part)
    })
}

pub fn is_eligible(path: &str) -> bool {
    let (directory, name) = match path.rfind('/') {
        Some(index) => (&path[..index], &path[index + 1..]),
        None => ("", path),
    };
    name.ends_with(".py")
        && name != PYTEST_CONFTEST
        && name != "__main__.py"
        && !exempt(directory)
        && !TEST_FILE_NAME.is_match(name)
}

fn field_children<'a>(node: Node<'a>, field: &str) -> Vec<Node<'a>> {
    let mut cursor = node.walk();
    node.children_by_field_name(field, &mut cursor).collect()
}

fn record_import(
    text: &str,
    node: Node<'_>,
    bindings: &mut FxHashMap<String, String>,
    imported: &mut FxHashMap<String, String>,
) {
    match node.kind() {
        "import_statement" => {
            for name in field_children(node, "name") {
                if name.kind() == "aliased_import" {
                    let Some(imported_name) = name.child_by_field_name("name") else {
                        continue;
                    };
                    let Some(alias) = name.child_by_field_name("alias") else {
                        continue;
                    };
                    bindings.insert(
                        node_text(text, alias).to_string(),
                        node_text(text, imported_name).to_string(),
                    );
                } else {
                    let value = node_text(text, name);
                    let root = value.split('.').next().unwrap_or(value);
                    bindings.insert(root.to_string(), root.to_string());
                }
            }
        }
        "import_from_statement" | "future_import_statement" => {
            let raw_module = if node.kind() == "future_import_statement" {
                "__future__"
            } else {
                node.child_by_field_name("module_name")
                    .map(|module| node_text(text, module))
                    .unwrap_or("")
            };
            let level = raw_module.bytes().take_while(|byte| *byte == b'.').count();
            let module = raw_module.trim_start_matches('.');
            let prefix = if level == 0 && !module.is_empty() {
                format!("{module}.")
            } else {
                String::new()
            };
            for name in field_children(node, "name") {
                let (local, original) = if name.kind() == "aliased_import" {
                    let Some(imported_name) = name.child_by_field_name("name") else {
                        continue;
                    };
                    let Some(alias) = name.child_by_field_name("alias") else {
                        continue;
                    };
                    (node_text(text, alias), node_text(text, imported_name))
                } else {
                    (node_text(text, name), node_text(text, name))
                };
                if local == "*" {
                    continue;
                }
                imported.insert(local.to_string(), original.to_string());
                if !prefix.is_empty() {
                    bindings.insert(local.to_string(), format!("{prefix}{original}"));
                }
            }
        }
        _ => {}
    }
}

struct Bindings<'a> {
    bindings: FxHashMap<String, String>,
    imported: FxHashMap<String, String>,
    classes: Vec<Node<'a>>,
}

fn collect_bindings<'a>(text: &str, root: Node<'a>) -> Bindings<'a> {
    let mut bindings = FxHashMap::default();
    let mut imported = FxHashMap::default();
    let mut classes = Vec::new();
    for node in subtree_nodes(root) {
        match node.kind() {
            "import_statement" | "import_from_statement" | "future_import_statement" => {
                record_import(text, node, &mut bindings, &mut imported);
            }
            "class_definition" => classes.push(node),
            _ => {}
        }
    }
    Bindings {
        bindings,
        imported,
        classes,
    }
}

fn qualify(name: &str, bindings: &FxHashMap<String, String>) -> Option<String> {
    let (head, dot, rest) = match name.find('.') {
        Some(index) => (&name[..index], ".", &name[index + 1..]),
        None => (name, "", ""),
    };
    let base = bindings.get(head)?;
    Some(format!("{base}{dot}{rest}"))
}

fn class_facts(
    text: &str,
    classes: &[Node<'_>],
    bindings: &FxHashMap<String, String>,
    imported: &FxHashMap<String, String>,
) -> Facts {
    let local: FxHashSet<&str> = classes
        .iter()
        .filter_map(|class| class.child_by_field_name("name"))
        .map(|name| node_text(text, name))
        .collect();
    let mut facts = Vec::new();
    for class in classes {
        let Some(name) = class.child_by_field_name("name") else {
            continue;
        };
        let name = node_text(text, name);
        let Some(superclasses) = class.child_by_field_name("superclasses") else {
            continue;
        };
        for base_node in named_children(superclasses) {
            let Some(base) = dotted_name(text, base_node) else {
                continue;
            };
            if qualify(&base, bindings).as_deref() == Some("pydantic_settings.BaseSettings") {
                facts.push((format!("D:{name}"), 0));
            }
            if local.contains(base.as_str()) {
                facts.push((format!("L:{name}:{base}"), 0));
                continue;
            }
            let tail = base.rsplit('.').next().unwrap_or(&base);
            facts.push((format!("E:{name}:{tail}"), 0));
            if let Some(original) = imported.get(&base) {
                facts.push((format!("E:{name}:{original}"), 0));
            }
        }
    }
    facts
}

fn upsert_min(rows: &mut Vec<(String, usize)>, key: String, line: usize) {
    match rows.iter_mut().find(|(existing, _)| *existing == key) {
        Some((_, existing_line)) => *existing_line = (*existing_line).min(line),
        None => rows.push((key, line)),
    }
}

fn factory_key(text: &str, call: Node<'_>, canonical: Option<String>) -> Option<String> {
    let mut canonical = canonical?;
    if let Some((_, replacement)) = FACTORY_ALIASES
        .iter()
        .find(|(original, _)| *original == canonical.as_str())
    {
        canonical = (*replacement).to_string();
    }
    if canonical == BOTO3_CLIENT {
        let arguments = call.child_by_field_name("arguments")?;
        let children = named_children(arguments);
        let mut candidates: Vec<Node<'_>> = Vec::new();
        if let Some(first) = children.iter().find(|child| child.kind() != "keyword_argument") {
            candidates.push(*first);
        }
        for child in &children {
            if child.kind() == "keyword_argument"
                && child
                    .child_by_field_name("name")
                    .is_some_and(|name| node_text(text, name) == "service_name")
                && let Some(value) = child.child_by_field_name("value")
            {
                candidates.push(value);
            }
        }
        let service = candidates
            .into_iter()
            .find_map(|candidate| python_string_value(text, candidate))?;
        return Some(format!("{BOTO3_CLIENT}(\"{service}\")"));
    }
    SINGLETON_FACTORIES.contains(&canonical.as_str()).then_some(canonical)
}

fn call_facts(
    text: &str,
    root: Node<'_>,
    bindings: &FxHashMap<String, String>,
    imported: &FxHashMap<String, String>,
    local: &FxHashSet<&str>,
) -> Facts {
    let mut calls: Facts = Vec::new();
    let mut settings: Facts = Vec::new();
    for node in subtree_nodes(root) {
        if node.kind() != "call" {
            continue;
        }
        let Some(function) = node.child_by_field_name("function") else {
            continue;
        };
        let Some(callee) = dotted_name(text, function) else {
            continue;
        };
        let line = node.start_position().row + 1;
        let canonical = qualify(&callee, bindings);
        if let Some(key) = factory_key(text, node, canonical.clone()) {
            upsert_min(&mut calls, key, line);
            continue;
        }
        if canonical.as_deref() == Some(BOTO3_CLIENT) {
            continue;
        }
        let dot = callee.rfind('.');
        let Some(dot) = dot else {
            let base = imported.get(&callee).map_or(callee.as_str(), String::as_str);
            let local_marker = if local.contains(callee.as_str()) {
                callee.as_str()
            } else {
                ""
            };
            upsert_min(&mut settings, format!("{base}:{local_marker}"), line);
            continue;
        };
        let head = &callee[..dot];
        let root_name = head.split('.').next().unwrap_or(head);
        if bindings.contains_key(root_name) || imported.contains_key(root_name) {
            let tail = &callee[dot + 1..];
            upsert_min(&mut settings, format!("{tail}:"), line);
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

pub fn extract_tree(tree: Option<&Tree>, text: &str, classes_only: bool) -> Facts {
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
    let mut facts = class_facts(text, &collected.classes, &collected.bindings, &collected.imported);
    if !facts.is_empty() {
        let normalized = nfkc_ascii(text);
        if !normalized.contains("pydantic_settings") || !normalized.contains("BaseSettings") {
            facts.retain(|(key, _)| !key.starts_with("D:"));
        }
    }
    if classes_only {
        return facts;
    }
    let local: FxHashSet<&str> = collected
        .classes
        .iter()
        .filter_map(|class| class.child_by_field_name("name"))
        .map(|name| node_text(text, name))
        .collect();
    facts.extend(call_facts(text, root, &collected.bindings, &collected.imported, &local));
    facts
}

pub fn extract_classes_only(text: &str) -> Facts {
    if !text.contains('(') {
        return Vec::new();
    }
    let tree = crate::imports::python_statements::parse_python_ast(text);
    extract_tree(tree.as_ref(), text, true)
}

pub fn worker_facts(path: &str, text: &str, tree: Option<&Tree>) -> Option<Facts> {
    if !is_eligible(path) {
        return None;
    }
    Some(extract_tree(tree, text, false))
}

pub fn may_call(text: &str, settings: &FxHashSet<String>) -> bool {
    if !text.contains('(') {
        return false;
    }
    let normalized = nfkc_ascii(text);
    FACTORY_ROOTS.iter().any(|root| normalized.contains(root))
        || settings.iter().any(|name| normalized.contains(name.as_str()))
}
