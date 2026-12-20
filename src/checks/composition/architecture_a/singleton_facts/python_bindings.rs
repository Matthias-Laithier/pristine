use super::super::common::{import_name_pairs, python_module_prefix};
use crate::syntax::parsing::subtree_nodes;
use crate::syntax::python_calls::import_bindings_in;
use crate::syntax::{ParsedFile, node_text};
use aho_corasick::AhoCorasick;
use rustc_hash::{FxHashMap, FxHashSet};
use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::LazyLock;
use tree_sitter::Node;

pub const FACTORY_ROOTS: &[&str] = string_list![
    "aiohttp" =>, "anthropic" =>, "asyncpg" =>, "boto3" =>, "httpx" =>, "mistralai" =>, "motor" =>, "openai" =>, "psycopg_pool" =>, "pymongo" =>, "qdrant_client" =>, "redis" =>, "requests" =>, "sqlalchemy" =>,
];

static FACTORY_ROOTS_AC: LazyLock<Option<AhoCorasick>> = LazyLock::new(|| AhoCorasick::new(FACTORY_ROOTS).ok());

pub fn nfkc_ascii(text: &str) -> Cow<'_, str> {
    if text.is_ascii() {
        return Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '\u{FF01}'..='\u{FF5E}' => {
                out.push(char::from_u32(ch as u32 - 0xFEE0).unwrap_or(ch));
            }
            _ => out.push(ch),
        }
    }
    Cow::Owned(out)
}

pub fn has_factory_root(normalized: &str) -> bool {
    FACTORY_ROOTS_AC.as_ref().map_or_else(
        || FACTORY_ROOTS.iter().any(|root| normalized.contains(*root)),
        |ac| ac.is_match(normalized),
    )
}

pub fn may_have_factory(text: &str) -> bool {
    has_factory_root(nfkc_ascii(text).as_ref())
}

fn record_from_import<'a>(
    text: &'a str,
    node: Node<'_>,
    future: &mut FxHashMap<&'a str, String>,
    imported: &mut FxHashMap<&'a str, &'a str>,
) {
    let prefix = if node.kind() == "future_import_statement" {
        python_module_prefix(text, node)
    } else {
        String::new()
    };
    for (local, original) in import_name_pairs(text, node) {
        imported.insert(local, original);
        if !prefix.is_empty() {
            future.insert(local, format!("{prefix}{original}"));
        }
    }
}

enum BaseBindings<'a> {
    Borrowed(&'a HashMap<String, String>),
    Owned(HashMap<String, String>),
}

impl BaseBindings<'_> {
    fn map(&self) -> &HashMap<String, String> {
        match self {
            Self::Borrowed(map) => map,
            Self::Owned(map) => map,
        }
    }
}

pub struct Bindings<'a> {
    base: BaseBindings<'a>,
    future: FxHashMap<&'a str, String>,
    pub imported: FxHashMap<&'a str, &'a str>,
    pub classes: Vec<Node<'a>>,
}

impl Bindings<'_> {
    pub fn get_binding(&self, name: &str) -> Option<&str> {
        if name == "*" {
            return None;
        }
        self.future
            .get(name)
            .or_else(|| self.base.map().get(name))
            .map(String::as_str)
    }

    pub fn contains_binding(&self, name: &str) -> bool {
        self.get_binding(name).is_some()
    }

    pub fn qualify(&self, name: &str) -> Option<String> {
        let (head, dot, rest) = match name.find('.') {
            Some(index) => (&name[..index], ".", &name[index + 1..]),
            None => (name, "", ""),
        };
        let base = self.get_binding(head)?;
        Some(format!("{base}{dot}{rest}"))
    }
}

pub fn collect_bindings<'a>(text: &'a str, root: Node<'a>) -> Bindings<'a> {
    let base = BaseBindings::Owned(import_bindings_in(text, root));
    let mut future = FxHashMap::default();
    let mut imported = FxHashMap::default();
    let mut classes = Vec::new();
    for node in subtree_nodes(root) {
        match node.kind() {
            "import_from_statement" | "future_import_statement" => {
                record_from_import(text, node, &mut future, &mut imported);
            }
            "class_definition" => classes.push(node),
            _ => {}
        }
    }
    Bindings {
        base,
        future,
        imported,
        classes,
    }
}

pub fn collect_bindings_from_parsed<'a>(parsed: &'a ParsedFile) -> Bindings<'a> {
    let mut future = FxHashMap::default();
    let mut imported = FxHashMap::default();
    for node in parsed.nodes_of(&["import_from_statement", "future_import_statement"]) {
        record_from_import(&parsed.text, node, &mut future, &mut imported);
    }
    let classes = if parsed.text.contains("class") {
        parsed.nodes_of(&["class_definition"])
    } else {
        Vec::new()
    };
    Bindings {
        base: BaseBindings::Borrowed(parsed.import_bindings_ref()),
        future,
        imported,
        classes,
    }
}

fn dotted_root_and_tail<'a>(text: &'a str, node: Node<'_>) -> Option<(&'a str, &'a str)> {
    let tail = node_text(text, node.child_by_field_name("attribute")?);
    let mut current = node.child_by_field_name("object")?;
    while current.kind() == "attribute" {
        current = current.child_by_field_name("object")?;
    }
    (current.kind() == "identifier").then(|| (node_text(text, current), tail))
}

pub fn setting_pair<'a>(
    text: &'a str,
    function: Node<'_>,
    bindings: &Bindings<'a>,
    local: &FxHashSet<&str>,
) -> Option<(&'a str, &'a str)> {
    if function.kind() == "identifier" {
        let callee = node_text(text, function);
        let base = bindings.imported.get(callee).copied().unwrap_or(callee);
        let marker = if local.contains(callee) { callee } else { "" };
        return Some((base, marker));
    }
    if function.kind() == "attribute"
        && let Some((root_name, tail)) = dotted_root_and_tail(text, function)
        && (bindings.contains_binding(root_name) || bindings.imported.contains_key(root_name))
    {
        return Some((tail, ""));
    }
    None
}
