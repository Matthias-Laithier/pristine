mod declarations;
mod resolvers;

pub use resolvers::{imported_reference, literal_value, model_bindings, model_client};

use std::sync::LazyLock;

use regex::Regex;
use rustc_hash::{FxHashMap, FxHashSet};
use tree_sitter::Node;

use crate::syntax::{ParsedFile, named_children, node_text};

use super::SCRIPT_SETTING_KEYS;

pub const TYPE_WRAPPERS: &[&str] = &["parenthesized_expression", "as_expression", "satisfies_expression"];
pub const DECLARATION_FIELDS: &[(&str, &str)] = &[
    ("variable_declarator", "name"),
    ("function_declaration", "name"),
    ("class_declaration", "name"),
    ("abstract_class_declaration", "name"),
    ("type_alias_declaration", "name"),
    ("interface_declaration", "name"),
    ("type_parameter", "name"),
    ("function_expression", "name"),
    ("required_parameter", "pattern"),
    ("optional_parameter", "pattern"),
    ("catch_clause", "parameter"),
    ("for_in_statement", "left"),
];
pub const TYPE_DECLARATIONS: &[&str] = &["type_alias_declaration", "interface_declaration", "type_parameter"];
pub const CLASS_DECLARATIONS: &[&str] = &["class_declaration", "abstract_class_declaration"];
pub const BINDING_NODE_KINDS: &[&str] = &[
    "import_statement",
    "variable_declarator",
    "function_declaration",
    "class_declaration",
    "abstract_class_declaration",
    "type_alias_declaration",
    "interface_declaration",
    "type_parameter",
    "function_expression",
    "required_parameter",
    "optional_parameter",
    "catch_clause",
    "for_in_statement",
    "method_definition",
    "generator_function_declaration",
    "function_definition",
    "lambda",
    "arrow_function",
];
pub const MODEL_FAMILIES: &str =
    "gpt|claude|mistral|gemini|llama|ministral|codestral|pixtral|magistral|devstral|voxtral";

pub(super) type ScopeTable<'a> = FxHashMap<usize, FxHashMap<String, Node<'a>>>;

static MODEL_FAMILY: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(&format!("(?i){MODEL_FAMILIES}")).ok());

#[derive(Debug, Default)]
pub struct ModelBindings<'a> {
    pub(super) values: ScopeTable<'a>,
    pub(super) types: ScopeTable<'a>,
    pub(super) runtime_imports: FxHashSet<usize>,
    pub(super) type_imports: FxHashSet<usize>,
    pub(super) assigned: FxHashSet<usize>,
}

impl<'a> ModelBindings<'a> {
    pub fn resolve(&self, use_node: Node<'a>, name: &str, annotation: bool) -> Option<Node<'a>> {
        let scopes = if annotation { &self.types } else { &self.values };
        std::iter::successors(Some(use_node), |current| current.parent())
            .find_map(|current| {
                let binding = scopes.get(&current.id()).and_then(|scope| scope.get(name)).copied()?;
                Some((annotation || !self.assigned.contains(&binding.id())).then_some(binding))
            })
            .flatten()
    }
}

pub fn unwrapped(node: Node<'_>) -> Node<'_> {
    crate::checks::core::values::unwrapped(node, TYPE_WRAPPERS)
}

fn option_entry<'a>(text: &'a str, entry: Node<'a>) -> Option<(&'a str, Node<'a>)> {
    match entry.kind() {
        "pair" => {
            let key = entry.child_by_field_name("key")?;
            let value = entry.child_by_field_name("value")?;
            Some((node_text(text, key).trim_matches(|ch| ch == '"' || ch == '\''), value))
        }
        "shorthand_property_identifier" => Some((node_text(text, entry), entry)),
        _ => None,
    }
}

pub fn script_options<'a>(parsed: &'a ParsedFile, call: Node<'a>) -> FxHashMap<&'a str, Node<'a>> {
    let text = parsed.text.as_str();
    let first = call
        .child_by_field_name("arguments")
        .and_then(|arguments| named_children(arguments).first().copied())
        .map(unwrapped)
        .filter(|node| node.kind() == "object");
    let Some(first) = first else {
        return FxHashMap::default();
    };
    named_children(first)
        .into_iter()
        .filter_map(|entry| option_entry(text, entry))
        .filter(|(key, _)| SCRIPT_SETTING_KEYS.contains(key))
        .collect()
}

fn has_reasoning_family(text: &str) -> bool {
    let bytes = text.as_bytes();
    (0..bytes.len()).any(|index| {
        matches!(bytes.get(index), Some(b'o' | b'O'))
            && matches!(bytes.get(index + 1), Some(b'1' | b'3' | b'4'))
            && !bytes.get(index + 2).is_some_and(|next| next.is_ascii_digit())
            && (index == 0 || !bytes[index - 1].is_ascii_alphanumeric())
    })
}

pub fn has_model_family(text: &str) -> bool {
    MODEL_FAMILY.as_ref().is_some_and(|regex| regex.is_match(text))
}

pub fn has_python_model_family(text: &str) -> bool {
    has_model_family(text) || has_reasoning_family(text)
}

pub fn is_script_model(parsed: &ParsedFile, value: Node<'_>, is_client: bool) -> bool {
    let text = parsed
        .node_text(value)
        .trim_matches(|ch| matches!(ch, '"' | '\'' | '`'));
    let literal = value.kind() == "string"
        || (value.kind() == "template_string"
            && named_children(value)
                .iter()
                .all(|child| child.kind() != "template_substitution"));
    literal && !text.is_empty() && (is_client || has_model_family(text) || text.contains('/'))
}

pub fn is_script_tuned(parsed: &ParsedFile, value: Node<'_>, neutral: f64) -> bool {
    matches!(value.kind(), "number" | "unary_expression")
        .then(|| {
            parsed
                .node_text(value)
                .replace('_', "")
                .parse::<f64>()
                .is_ok_and(|number| number != neutral)
        })
        .unwrap_or(false)
}
