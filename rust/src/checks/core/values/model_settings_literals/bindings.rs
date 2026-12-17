//! Script model bindings: which identifiers name a model SDK client, and what
//! a call-site option value resolves to (SAFE-13 support).

use std::sync::LazyLock;

use regex::Regex;
use rustc_hash::{FxHashMap, FxHashSet};
use tree_sitter::Node;

use crate::clients::libraries::SCRIPT_MODEL_CLIENTS;
use crate::clients::literals::string_content;
use crate::clients::script_calls::{LEXICAL_SCOPES, bound_names};
use crate::clients::script_imports::{import_bindings, is_type_only_import};
use crate::syntax::python_scopes::ancestors;
use crate::syntax::{FUNCTION_KINDS, ParsedFile, named_children, node_text};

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

static MODEL_FAMILY: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(&format!("(?i){MODEL_FAMILIES}")).expect("valid model family regex"));

#[derive(Debug, Default)]
pub struct ModelBindings<'a> {
    values: FxHashMap<usize, FxHashMap<String, Node<'a>>>,
    types: FxHashMap<usize, FxHashMap<String, Node<'a>>>,
    runtime_imports: FxHashSet<usize>,
    type_imports: FxHashSet<usize>,
    assigned: FxHashSet<usize>,
}

impl<'a> ModelBindings<'a> {
    /// Nearest enclosing declaration of `name`, walking outwards from `use`.
    pub fn resolve(&self, use_node: Node<'a>, name: &str, annotation: bool) -> Option<Node<'a>> {
        let scopes = if annotation { &self.types } else { &self.values };
        let mut holder = Some(use_node);
        while let Some(current) = holder {
            if let Some(binding) = scopes.get(&current.id()).and_then(|scope| scope.get(name)).copied() {
                return if !annotation && self.assigned.contains(&binding.id()) {
                    None
                } else {
                    Some(binding)
                };
            }
            holder = current.parent();
        }
        None
    }

    fn register_import(&mut self, parsed: &ParsedFile, statement: Node<'a>) {
        let text = parsed.text.as_str();
        let owner = declaration_scope(parsed, statement).id();
        let model_sdk = string_content(parsed, statement.child_by_field_name("source"))
            .is_some_and(|source| SCRIPT_MODEL_CLIENTS.contains(&source.as_str()));
        let type_only = is_type_only_import(statement);
        let mut items = Vec::new();
        for binding in import_bindings(statement) {
            if binding.kind() == "named_imports" {
                items.extend(named_children(binding));
            } else {
                items.push(binding);
            }
        }
        for item in items {
            let node = if item.kind() == "namespace_import" {
                item.named_child(0)
            } else {
                item.child_by_field_name("alias")
                    .or_else(|| item.child_by_field_name("name"))
            };
            let name = node
                .map(|node| node_text(text, node))
                .unwrap_or_else(|| node_text(text, item))
                .to_string();
            self.types.entry(owner).or_default().insert(name.clone(), item);
            if model_sdk {
                self.type_imports.insert(item.id());
            }
            if type_only || is_type_only_import(item) {
                continue;
            }
            self.values.entry(owner).or_default().insert(name, item);
            if model_sdk {
                self.runtime_imports.insert(item.id());
            }
        }
    }

    fn register_declaration(&mut self, parsed: &ParsedFile, node: Node<'a>) {
        let text = parsed.text.as_str();
        let field = DECLARATION_FIELDS
            .iter()
            .find(|(kind, _)| *kind == node.kind())
            .map(|(_, field)| *field);
        if FUNCTION_KINDS.contains(&node.kind()) {
            let mut parameters = Vec::new();
            if let Some(declared) = node.child_by_field_name("parameters") {
                parameters.extend(named_children(declared));
            }
            if let Some(single) = node.child_by_field_name("parameter") {
                parameters.push(single);
            }
            for parameter in parameters {
                let scope = self.values.entry(node.id()).or_default();
                for name in bound_names(parsed, Some(parameter)) {
                    scope.insert(name, parameter);
                }
            }
        }
        let names: FxHashSet<String> =
            if TYPE_DECLARATIONS.contains(&node.kind()) || CLASS_DECLARATIONS.contains(&node.kind()) {
                node.child_by_field_name("name")
                    .map(|name| node_text(text, name).to_string())
                    .into_iter()
                    .collect()
            } else {
                field
                    .map(|field| bound_names(parsed, node.child_by_field_name(field)))
                    .unwrap_or_default()
            };
        if names.is_empty() {
            return;
        }
        let owns = matches!(node.kind(), "catch_clause" | "function_expression")
            || (node.kind() == "for_in_statement"
                && node
                    .child_by_field_name("kind")
                    .is_some_and(|kind| node_text(text, kind) != "var"));
        let owner = if owns || (FUNCTION_KINDS.contains(&node.kind()) && field.is_none()) {
            node.id()
        } else {
            declaration_scope(parsed, node).id()
        };
        if TYPE_DECLARATIONS.contains(&node.kind()) {
            bind_table(&mut self.types, owner, &names, node);
        } else {
            bind_table(&mut self.values, owner, &names, node);
            if CLASS_DECLARATIONS.contains(&node.kind()) {
                bind_table(&mut self.types, owner, &names, node);
            }
        }
    }
}

fn bind_table<'a>(
    table: &mut FxHashMap<usize, FxHashMap<String, Node<'a>>>,
    owner: usize,
    names: &FxHashSet<String>,
    node: Node<'a>,
) {
    let scope = table.entry(owner).or_default();
    for name in names {
        scope.insert(name.clone(), node);
    }
}

pub fn unwrapped(mut node: Node<'_>) -> Node<'_> {
    while TYPE_WRAPPERS.contains(&node.kind()) && node.named_child_count() > 0 {
        if let Some(inner) = node.named_child(0) {
            node = inner;
        } else {
            break;
        }
    }
    node
}

fn is_model_scope(kind: &str) -> bool {
    FUNCTION_KINDS.contains(&kind) || LEXICAL_SCOPES.contains(&kind)
}

fn is_function_local_scope(kind: &str) -> bool {
    FUNCTION_KINDS.contains(&kind) || kind == "program"
}

fn declaration_scope<'a>(parsed: &'a ParsedFile, node: Node<'a>) -> Node<'a> {
    let function_local = matches!(
        node.kind(),
        "required_parameter" | "optional_parameter" | "type_parameter"
    ) || node
        .parent()
        .is_some_and(|parent| parent.kind() == "variable_declaration")
        || (node.kind() == "for_in_statement"
            && node
                .child_by_field_name("kind")
                .is_some_and(|kind| parsed.node_text(kind) == "var"));
    ancestors(node)
        .into_iter()
        .find(|ancestor| {
            if function_local {
                is_function_local_scope(ancestor.kind())
            } else {
                is_model_scope(ancestor.kind())
            }
        })
        .unwrap_or(node)
}

pub fn model_bindings(parsed: &ParsedFile) -> ModelBindings<'_> {
    let mut bindings = ModelBindings::default();
    for node in parsed.nodes_of(BINDING_NODE_KINDS) {
        if node.kind() == "import_statement" {
            bindings.register_import(parsed, node);
        } else {
            bindings.register_declaration(parsed, node);
        }
    }
    let mut assigned: FxHashSet<usize> = FxHashSet::default();
    for node in parsed.nodes_of(&[
        "assignment_expression",
        "augmented_assignment_expression",
        "update_expression",
    ]) {
        let target = node
            .child_by_field_name("left")
            .or_else(|| node.child_by_field_name("argument"));
        for name in bound_names(parsed, target) {
            if let Some(declaration) = bindings.resolve(node, &name, false) {
                assigned.insert(declaration.id());
            }
        }
    }
    bindings.assigned = assigned;
    bindings
}

/// The literal a call-site option resolves to through a same-scope constant.
pub fn literal_value<'a>(parsed: &ParsedFile, value: Node<'a>, bindings: &ModelBindings<'a>) -> Node<'a> {
    let value = unwrapped(value);
    if !matches!(value.kind(), "identifier" | "shorthand_property_identifier") {
        return value;
    }
    let Some(declaration) = bindings.resolve(value, parsed.node_text(value), false) else {
        return value;
    };
    let Some(name) = declaration.child_by_field_name("name") else {
        return value;
    };
    if name.kind() != "identifier" {
        return value;
    }
    let Some(initial) = declaration.child_by_field_name("value") else {
        return value;
    };
    unwrapped(initial)
}

pub fn imported_reference(parsed: &ParsedFile, node: Node<'_>, bindings: &ModelBindings<'_>, annotation: bool) -> bool {
    let name = parsed.node_text(node);
    let head = name.split('.').next().unwrap_or("");
    bindings.resolve(node, head, annotation).is_some_and(|declaration| {
        let imports = if annotation {
            &bindings.type_imports
        } else {
            &bindings.runtime_imports
        };
        imports.contains(&declaration.id())
    })
}

fn sdk_annotation(parsed: &ParsedFile, node: Node<'_>, bindings: &ModelBindings<'_>) -> bool {
    if matches!(node.kind(), "type_identifier" | "nested_type_identifier") {
        return imported_reference(parsed, node, bindings, true);
    }
    if !matches!(node.kind(), "type_annotation" | "union_type" | "parenthesized_type") {
        return false;
    }
    let mut pending = named_children(node);
    while let Some(current) = pending.pop() {
        if matches!(current.kind(), "type_identifier" | "nested_type_identifier") {
            if imported_reference(parsed, current, bindings, true) {
                return true;
            }
            continue;
        }
        if matches!(current.kind(), "type_annotation" | "union_type" | "parenthesized_type") {
            pending.extend(named_children(current));
        }
    }
    false
}

/// Whether the call target is a model SDK client, resolved through imports,
/// annotations, constructor aliases, and assignments.
pub fn model_client(parsed: &ParsedFile, call: Node<'_>, bindings: &ModelBindings<'_>) -> bool {
    let Some(function) = call.child_by_field_name("function") else {
        return false;
    };
    if imported_reference(parsed, function, bindings, false) {
        return true;
    }
    let head = parsed.node_text(function).split('.').next().unwrap_or("");
    let Some(declaration) = bindings.resolve(call, head, false) else {
        return false;
    };
    let pattern = declaration
        .child_by_field_name("name")
        .or_else(|| declaration.child_by_field_name("pattern"));
    let Some(pattern) = pattern else {
        return false;
    };
    if pattern.kind() != "identifier" {
        return false;
    }
    if let Some(annotation) = declaration.child_by_field_name("type")
        && sdk_annotation(parsed, annotation, bindings)
    {
        return true;
    }
    let Some(value) = declaration.child_by_field_name("value").map(unwrapped) else {
        return false;
    };
    value
        .child_by_field_name("constructor")
        .or_else(|| value.child_by_field_name("function"))
        .is_some_and(|constructor| imported_reference(parsed, constructor, bindings, false))
}

/// Options passed as the first object argument of a call.
pub fn script_options<'a>(parsed: &'a ParsedFile, call: Node<'a>) -> FxHashMap<&'a str, Node<'a>> {
    let text = parsed.text.as_str();
    let mut options = FxHashMap::default();
    let Some(arguments) = call.child_by_field_name("arguments") else {
        return options;
    };
    let Some(first) = arguments.named_child(0).map(unwrapped) else {
        return options;
    };
    if first.kind() != "object" {
        return options;
    }
    for entry in named_children(first) {
        match entry.kind() {
            "pair" => {
                let (Some(key), Some(value)) = (entry.child_by_field_name("key"), entry.child_by_field_name("value"))
                else {
                    continue;
                };
                options.insert(node_text(text, key).trim_matches(|ch| ch == '"' || ch == '\''), value);
            }
            "shorthand_property_identifier" => {
                options.insert(node_text(text, entry), entry);
            }
            _ => {}
        }
    }
    options
}

fn has_reasoning_family(text: &str) -> bool {
    let characters: Vec<char> = text.chars().collect();
    for (index, character) in characters.iter().enumerate() {
        if !matches!(character, 'o' | 'O') {
            continue;
        }
        if !matches!(characters.get(index + 1), Some('1' | '3' | '4')) {
            continue;
        }
        if characters.get(index + 2).is_some_and(|next| next.is_ascii_digit()) {
            continue;
        }
        if index > 0 && characters[index - 1].is_ascii_alphanumeric() {
            continue;
        }
        return true;
    }
    false
}

/// Whether the text names a known model family (case-insensitive).
pub fn has_model_family(text: &str) -> bool {
    MODEL_FAMILY.is_match(text)
}

/// Whether the text names a model family, including the o1/o3/o4 reasoning
/// families that only count as standalone tokens.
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
    if !matches!(value.kind(), "number" | "unary_expression") {
        return false;
    }
    parsed
        .node_text(value)
        .replace('_', "")
        .parse::<f64>()
        .is_ok_and(|number| number != neutral)
}
