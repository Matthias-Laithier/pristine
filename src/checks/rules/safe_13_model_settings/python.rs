use std::collections::HashMap;
use std::sync::LazyLock;

use regex::Regex;
use rustc_hash::{FxHashMap, FxHashSet};
use tree_sitter::Node;

use super::bindings::has_python_model_family;
use super::{
    BOUND_SOURCE_KINDS, NUMBER_KINDS, PYTHON_SAMPLING, PYTHON_SETTING_KEYS, TYPE_NAME_KINDS, hardcoded, resolved,
    setting_finding,
};
use crate::checks::core::values::last_named_child;
use crate::checks::definitions::FileVisitor;
use crate::clients::libraries::PYTHON_MODEL_CLIENTS;
use crate::reports::findings::Finding;
use crate::syntax::ParsedFile;
use crate::syntax::calls::callee_of;
use crate::syntax::parsing::{top_level_statements, typed_subtree_nodes};
use crate::syntax::python_calls::qualified_callee;
use crate::syntax::python_strings::is_constant_string;

pub(super) const PYTHON_KINDS: &[&str] = &["keyword_argument"];

static DECIMAL: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"\A(?:\d+\.?\d*|\.\d+)(?:[eE][-+]?\d+)?\z").ok());
static IDENTIFIER_TOKEN: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\A[\w.:@/-]+\z").ok());
static VENDOR_PREFIXED: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\A[\w.-]+/[\w.:@-]+\z").ok());

fn matches(regex: &LazyLock<Option<Regex>>, text: &str) -> bool {
    regex.as_ref().is_some_and(|regex| regex.is_match(text))
}

fn is_python_model(parsed: &ParsedFile, node: Node<'_>, is_client: bool) -> bool {
    let text = parsed.node_text(node).trim_matches(|ch| ch == '\'' || ch == '"');
    is_constant_string(node)
        && matches(&IDENTIFIER_TOKEN, text)
        && (is_client || has_python_model_family(text) || matches(&VENDOR_PREFIXED, text))
}

fn is_python_tuned(parsed: &ParsedFile, node: Node<'_>, neutral: f64) -> bool {
    let op = match node.kind() {
        "unary_operator" => last_named_child(node).unwrap_or(node),
        _ => node,
    };
    if !NUMBER_KINDS.contains(&op.kind()) {
        return false;
    }
    let text = parsed.node_text(op).replace('_', "");
    if !matches(&DECIMAL, &text) {
        return true;
    }
    text.parse::<f64>() != Ok(neutral)
}

fn is_model_sdk(name: &str, bindings: &HashMap<String, String>) -> bool {
    let Some(qualified) = qualified_callee(name, bindings) else {
        return false;
    };
    PYTHON_MODEL_CLIENTS
        .iter()
        .any(|client| qualified == *client || qualified.strip_prefix(client).is_some_and(|rest| rest.starts_with('.')))
}

fn source_is_model(parsed: &ParsedFile, source: Node<'_>, bindings: &HashMap<String, String>) -> bool {
    match source.kind() {
        "call" => is_model_sdk(callee_of(&parsed.text, source).as_ref(), bindings),
        "type" => typed_subtree_nodes(source, TYPE_NAME_KINDS)
            .into_iter()
            .any(|node| is_model_sdk(parsed.node_text(node), bindings)),
        _ => false,
    }
}

fn python_clients(parsed: &ParsedFile, bindings: &HashMap<String, String>) -> FxHashSet<String> {
    typed_subtree_nodes(parsed.root(), BOUND_SOURCE_KINDS)
        .into_iter()
        .flat_map(|node| match node.kind() {
            "assignment" => {
                let left = node.child_by_field_name("left");
                vec![
                    (left, node.child_by_field_name("right")),
                    (left, node.child_by_field_name("type")),
                ]
            }
            "typed_parameter" | "typed_default_parameter" => vec![(
                node.child_by_field_name("name").or_else(|| node.named_child(0)),
                node.child_by_field_name("type"),
            )],
            "as_pattern" => vec![(node.child_by_field_name("alias"), node.named_child(0))],
            _ => Vec::new(),
        })
        .filter_map(|(target, source)| {
            let (Some(target), Some(source)) = (target, source) else {
                return None;
            };
            source_is_model(parsed, source, bindings).then(|| parsed.node_text(target).to_string())
        })
        .collect()
}

fn is_client_call(callee: &str, bindings: &HashMap<String, String>, clients: &FxHashSet<String>) -> bool {
    is_model_sdk(callee, bindings)
        || callee
            .match_indices('.')
            .any(|(index, _)| clients.contains(&callee[..index]))
}

fn setting_argument<'a>(parsed: &'a ParsedFile, argument: Node<'a>) -> Option<(Node<'a>, &'a str, Node<'a>)> {
    let name = argument
        .child_by_field_name("name")
        .map(|name| parsed.node_text(name))?;
    if !PYTHON_SETTING_KEYS.contains(&name) {
        return None;
    }
    let arguments = argument.parent()?;
    let call = arguments.parent()?;
    (arguments.kind() == "argument_list" && call.kind() == "call").then_some((
        call,
        name,
        argument.child_by_field_name("value").unwrap_or(argument),
    ))
}

fn module_literals<'a>(parsed: &'a ParsedFile) -> FxHashMap<&'a str, Node<'a>> {
    top_level_statements(parsed)
        .into_iter()
        .filter(|statement| statement.kind() == "assignment")
        .filter_map(|statement| {
            let name = statement.child_by_field_name("left")?;
            let value = statement.child_by_field_name("right")?;
            Some((parsed.node_text(name), value))
        })
        .collect()
}

#[derive(Default)]
struct PythonSettingsVisitor<'a> {
    calls: Vec<(Node<'a>, FxHashMap<&'a str, Node<'a>>)>,
    slots: FxHashMap<usize, usize>,
}

impl<'a> FileVisitor<'a> for PythonSettingsVisitor<'a> {
    fn visit(&mut self, parsed: &'a ParsedFile, node: Node<'a>) {
        let Some((call, name, value)) = setting_argument(parsed, node) else {
            return;
        };
        let slot = *self.slots.entry(call.id()).or_insert_with(|| {
            self.calls.push((call, FxHashMap::default()));
            self.calls.len() - 1
        });
        self.calls[slot].1.insert(name, value);
    }

    fn finish(self: Box<Self>, parsed: &'a ParsedFile, out: &mut Vec<Finding>) {
        if self.calls.is_empty() {
            return;
        }
        let literals = module_literals(parsed);
        let bindings = parsed.import_bindings_ref();
        let clients = python_clients(parsed, bindings);
        let mut findings = Vec::new();
        for (call, values) in self.calls {
            let callee = callee_of(&parsed.text, call);
            let is_client = is_client_call(callee.as_ref(), bindings, &clients);
            findings.extend(
                hardcoded(
                    &values,
                    PYTHON_SAMPLING,
                    is_client,
                    |node| resolved(parsed, node, &literals),
                    |node, is_client| is_python_model(parsed, node, is_client),
                    |node, neutral| is_python_tuned(parsed, node, neutral),
                )
                .into_iter()
                .map(|(name, value)| setting_finding(parsed, name, value, &literals)),
            );
        }
        findings.sort_by_key(|finding| finding.line);
        out.extend(findings);
    }
}

pub(super) fn start_python<'a>() -> Box<dyn FileVisitor<'a> + 'a> {
    Box::new(PythonSettingsVisitor::default())
}
