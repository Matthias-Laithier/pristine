use rustc_hash::FxHashSet;
use tree_sitter::Node;

use crate::checks::boundaries::execution_a::common::{
    self, Bindings, children_if, compact, compact_node, first_child_if, unwrapped,
};
use crate::syntax::parsing::owned_nodes;
use crate::syntax::python_scopes::ancestors;
use crate::syntax::{ParsedFile, named_children};

pub const SCOPE_BREAKS: &[&str] = &["function_definition", "lambda"];
const ENTER_METHODS: &[&str] = &["enter_context", "enter_async_context"];
const DIRECT_EXITS: &[&str] = &["with_item", "return_statement", "yield"];
const MANAGED_CLIENTS: &[&str] = &["httpx.Client", "httpx.AsyncClient", "aiohttp.ClientSession"];
const MANAGED_RESOURCES: &[&str] = &[
    "builtins.open",
    "io.open",
    "tempfile.NamedTemporaryFile",
    "subprocess.Popen",
];
const CLOSE_METHODS: &[&str] = &["close", "aclose"];
const FINALLY_METHODS: &[&str] = &["close", "release", "wait", "communicate"];
const PARENS: &[&str] = &["parenthesized_expression"];

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Client,
    Resource,
    Lock,
}

pub struct ManagedSets {
    pub managed: FxHashSet<String>,
    pub closed: FxHashSet<String>,
    pub cleaned: FxHashSet<String>,
    pub handed: FxHashSet<String>,
}

fn is_attr_assign(node: Node<'_>) -> bool {
    node.kind() == "assignment"
        && node
            .child_by_field_name("left")
            .is_some_and(|left| left.kind() == "attribute")
}

pub fn in_context_or_return(parsed: &ParsedFile, node: Node<'_>) -> bool {
    for ancestor in ancestors(node) {
        if SCOPE_BREAKS.contains(&ancestor.kind()) {
            return false;
        }
        if DIRECT_EXITS.contains(&ancestor.kind()) || is_attr_assign(ancestor) {
            return true;
        }
        if ancestor.kind() == "call" && ENTER_METHODS.contains(&common::tail(&common::callee(parsed, ancestor))) {
            return true;
        }
    }
    false
}

pub fn direct_ids(parsed: &ParsedFile, node: Node<'_>) -> FxHashSet<String> {
    named_children(node)
        .into_iter()
        .flat_map(|child| {
            unwrapped(Some(child), PARENS)
                .map(|node| children_if(node, &["tuple", "expression_list"]))
                .unwrap_or_default()
        })
        .filter(|item| item.kind() == "identifier")
        .map(|item| parsed.node_text(item).to_string())
        .collect()
}

fn with_managed_name(parsed: &ParsedFile, node: Node<'_>) -> Option<String> {
    let value = node
        .child_by_field_name("value")
        .or_else(|| named_children(node).first().copied())?;
    let inner = first_child_if(value, &["as_pattern"]);
    let unwrapped = unwrapped(Some(inner), PARENS)?;
    (unwrapped.kind() == "identifier").then(|| parsed.node_text(unwrapped).to_string())
}

pub fn managed_names(parsed: &ParsedFile, node: Node<'_>) -> FxHashSet<String> {
    let mut names = FxHashSet::default();
    match node.kind() {
        "call" => {
            if let Some(arguments) = node.child_by_field_name("arguments")
                && ENTER_METHODS.contains(&common::tail(&common::callee(parsed, node)))
            {
                names.extend(direct_ids(parsed, arguments));
            }
        }
        "with_item" => names.extend(with_managed_name(parsed, node)),
        "return_statement" | "yield" => names.extend(direct_ids(parsed, node)),
        _ if is_attr_assign(node) => names.extend(
            unwrapped(node.child_by_field_name("right"), PARENS)
                .filter(|right| right.kind() == "identifier")
                .map(|right| parsed.node_text(right).to_string()),
        ),
        _ => {}
    }
    names
}

pub fn classify_call(parsed: &ParsedFile, call: Node<'_>, bindings: &Bindings) -> Option<(Kind, String, String)> {
    let raw = common::callee(parsed, call).into_owned();
    let qualified = common::qualified(&raw, bindings);
    if let Some(qualified) = qualified.as_ref()
        && MANAGED_CLIENTS.contains(&qualified.as_str())
    {
        return Some((Kind::Client, qualified.clone(), String::new()));
    }
    if (raw == "open" && !bindings.contains_key("open"))
        || qualified
            .as_ref()
            .is_some_and(|qualified| MANAGED_RESOURCES.contains(&qualified.as_str()))
    {
        return Some((
            Kind::Resource,
            qualified.unwrap_or_else(|| "open".to_string()),
            String::new(),
        ));
    }
    let (receiver, method) = raw.rsplit_once('.')?;
    if method == "acquire" && !receiver.is_empty() {
        let receiver = receiver.to_string();
        return Some((Kind::Lock, raw, receiver));
    }
    None
}

fn method_receiver(parsed: &ParsedFile, call: Node<'_>, methods: &[&str]) -> Option<String> {
    if call.kind() != "call" {
        return None;
    }
    let callee = compact(parsed, call.child_by_field_name("function"));
    let (receiver, method) = callee.rsplit_once('.')?;
    methods.contains(&method).then(|| receiver.to_string())
}

fn handed_ids(parsed: &ParsedFile, call: Node<'_>) -> FxHashSet<String> {
    let Some(arguments) = call.child_by_field_name("arguments") else {
        return FxHashSet::default();
    };
    let callee = compact_node(parsed, call.child_by_field_name("function").unwrap_or(call));
    let tail = callee.rsplit('.').next().unwrap_or("");
    if tail.is_empty() || !(tail.chars().next().is_some_and(char::is_uppercase) || tail.starts_with('_')) {
        return FxHashSet::default();
    }
    direct_ids(parsed, arguments)
}

pub fn fn_sets(parsed: &ParsedFile, function: Node<'_>) -> ManagedSets {
    let nodes = owned_nodes(function, SCOPE_BREAKS);
    let calls: Vec<Node<'_>> = nodes.iter().copied().filter(|node| node.kind() == "call").collect();
    let closed = calls
        .iter()
        .filter_map(|call| method_receiver(parsed, *call, CLOSE_METHODS))
        .collect();
    let cleaned = nodes
        .iter()
        .filter(|node| node.kind() == "finally_clause")
        .flat_map(|node| owned_nodes(*node, SCOPE_BREAKS))
        .filter_map(|call| method_receiver(parsed, call, FINALLY_METHODS))
        .collect();
    let handed = calls.iter().flat_map(|call| handed_ids(parsed, *call)).collect();
    let managed = nodes.into_iter().flat_map(|node| managed_names(parsed, node)).collect();
    ManagedSets {
        managed,
        closed,
        cleaned,
        handed,
    }
}
