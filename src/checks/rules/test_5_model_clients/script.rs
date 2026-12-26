use super::{all_environment_reads, is_within};
use crate::clients::libraries::SCRIPT_MODEL_CLIENTS;
use crate::clients::literals::string_content;
use crate::clients::script_imports::{binding_targets, import_bindings as script_import_bindings, is_type_only_import};
use crate::syntax::fields::{child_by_field_id, field_ids};
use crate::syntax::parsing::compact_text;
use crate::syntax::{ParsedFile, line_of, named_children};
use rustc_hash::{FxHashMap, FxHashSet};
use std::cell::OnceCell;
use tree_sitter::Node;
const SCRIPT_ENVIRONMENTS: &[&str] = &["process.env", "import.meta.env"];
const SCRIPT_LOCAL_CLIENT_KEYS: &[&str] = &["baseURL", "fetch", "serverURL", "httpClient"];
const API_KEY: &str = "apiKey";
const OBJECT: &str = "object";
const PAIR: &str = "pair";
const SHORTHAND: &str = "shorthand_property_identifier";
const IDENTIFIER: &str = "identifier";
fn object_entries<'a>(parsed: &ParsedFile, call: Node<'a>) -> Option<Vec<Node<'a>>> {
    let arguments = child_by_field_id(call, field_ids(parsed.language).arguments)?;
    let options = arguments.named_child(0)?;
    (parsed.kind_of(options) == OBJECT).then(|| named_children(options))
}
fn entry_key<'a>(parsed: &'a ParsedFile, entry: Node<'_>) -> Option<&'a str> {
    match parsed.kind_of(entry) {
        SHORTHAND => Some(parsed.node_text(entry)),
        PAIR => parsed.text_of(child_by_field_id(entry, field_ids(parsed.language).key)),
        _ => None,
    }
}
fn api_key_entry<'a>(parsed: &ParsedFile, entry: Node<'a>) -> Option<Node<'a>> {
    let kind = parsed.kind_of(entry);
    if kind == SHORTHAND {
        return (parsed.node_text(entry) == API_KEY).then_some(entry);
    }
    if kind != PAIR {
        return None;
    }
    let fields = field_ids(parsed.language);
    let key = child_by_field_id(entry, fields.key)?;
    child_by_field_id(entry, fields.value).filter(|_| parsed.node_text(key) == API_KEY)
}
fn is_implicit_script_live_client(parsed: &ParsedFile, call: Node<'_>) -> bool {
    if parsed.kind_of(call) != "new_expression" {
        return false;
    }
    let Some(entries) = object_entries(parsed, call) else {
        return child_by_field_id(call, field_ids(parsed.language).arguments)
            .is_none_or(|arguments| arguments.named_child_count() == 0);
    };
    if entries.iter().any(|entry| parsed.kind_of(*entry) == "spread_element") {
        return false;
    }
    !entries
        .iter()
        .filter_map(|entry| entry_key(parsed, *entry))
        .any(|key| key == API_KEY || SCRIPT_LOCAL_CLIENT_KEYS.contains(&key))
}
fn declared_reads<'a>(
    parsed: &ParsedFile,
    value: Node<'a>,
    declared: &FxHashMap<String, Vec<Node<'a>>>,
) -> (bool, Option<String>) {
    let reads: Vec<(bool, Option<String>)> = declared
        .get(parsed.node_text(value))
        .map(|sources| {
            sources
                .iter()
                .map(|source| script_env_key(parsed, *source, None))
                .collect()
        })
        .unwrap_or_default();
    all_environment_reads(&reads)
}
fn environment_key<'a>(parsed: &ParsedFile, value: Node<'a>) -> Option<(bool, Option<String>)> {
    if !matches!(value.kind(), "member_expression" | "subscript_expression") {
        return Some((false, None));
    }
    let container = value.child_by_field_name("object")?;
    if !SCRIPT_ENVIRONMENTS.contains(&compact_text(&parsed.text, Some(container)).as_ref()) {
        return Some((false, None));
    }
    let key = value
        .child_by_field_name("property")
        .or_else(|| value.child_by_field_name("index"));
    let name = key
        .map(|key| parsed.node_text(key).trim_matches(['"', '\'', '`']))
        .unwrap_or("");
    Some((true, (!name.is_empty()).then(|| name.to_string())))
}
fn script_env_key<'a>(
    parsed: &ParsedFile,
    value: Node<'a>,
    declared: Option<&FxHashMap<String, Vec<Node<'a>>>>,
) -> (bool, Option<String>) {
    if matches!(value.kind(), IDENTIFIER | SHORTHAND) {
        return declared.map_or((false, None), |declared| declared_reads(parsed, value, declared));
    }
    environment_key(parsed, value).unwrap_or((false, None))
}
fn model_module(parsed: &ParsedFile, statement: Node<'_>) -> bool {
    string_content(parsed, statement.child_by_field_name("source"))
        .is_some_and(|source| is_within(&source, SCRIPT_MODEL_CLIENTS, '/'))
}
fn imported_clients(parsed: &ParsedFile) -> FxHashSet<String> {
    parsed
        .nodes_of(&["import_statement"])
        .into_iter()
        .filter(|statement| !is_type_only_import(*statement) && model_module(parsed, *statement))
        .flat_map(script_import_bindings)
        .flat_map(|binding| binding_targets(parsed, binding, "", false))
        .map(|(local, _)| local)
        .collect()
}
fn api_key_node<'a>(parsed: &ParsedFile, call: Node<'a>) -> Option<Node<'a>> {
    object_entries(parsed, call)?
        .into_iter()
        .find_map(|entry| api_key_entry(parsed, entry))
}
fn live_client_call<'a>(
    parsed: &'a ParsedFile,
    call: Node<'a>,
    clients: &FxHashSet<String>,
    declared: &OnceCell<FxHashMap<String, Vec<Node<'a>>>>,
) -> Option<(usize, Option<String>)> {
    let field = if parsed.kind_of(call) == "new_expression" {
        "constructor"
    } else {
        "function"
    };
    let callee = parsed.text_of(call.child_by_field_name(field)).unwrap_or("");
    if !clients.contains(callee.split('.').next().unwrap_or("")) {
        return None;
    }
    let Some(key) = api_key_node(parsed, call) else {
        return is_implicit_script_live_client(parsed, call)
            .then_some(None)
            .map(|key| (line_of(call), key));
    };
    let map = declared.get_or_init(|| super::declared_values(parsed, "variable_declarator", "name", "value"));
    let (is_environment, name) = script_env_key(parsed, key, Some(map));
    is_environment.then_some(name).map(|key| (line_of(call), key))
}
pub(super) fn live_clients(parsed: &ParsedFile) -> Option<(usize, Option<String>)> {
    if !parsed.text.contains("import") {
        return None;
    }
    let clients = imported_clients(parsed);
    if clients.is_empty() {
        return None;
    }
    let declared = OnceCell::new();
    parsed
        .nodes_of(&["new_expression", "call_expression"])
        .into_iter()
        .find_map(|call| live_client_call(parsed, call, &clients, &declared))
}
