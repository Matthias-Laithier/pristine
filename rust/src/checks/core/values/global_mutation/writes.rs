//! Module-level bindings and the writes that mutate them (SAFE-10).

use std::borrow::Cow;
use std::collections::HashMap;

use rustc_hash::FxHashMap;
use tree_sitter::Node;

use crate::syntax::parsing::top_level_statements;
use crate::syntax::python_calls::qualified_callee;
use crate::syntax::python_scopes::ancestors;
use crate::syntax::{Language, ParsedFile, named_children, node_text};

/// Scope boundaries used when attributing a write to a function.
pub const SCOPE_KINDS: &[&str] = &[
    "function_definition",
    "function_declaration",
    "generator_function_declaration",
    "method_definition",
    "lambda",
    "arrow_function",
    "function_expression",
    "generator_function",
];

/// The shape a module-level binding was declared with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    Rebinds,
    PythonCollection,
    Array,
    Object,
    Collection,
}

const ALL_KINDS: [Kind; 5] = [
    Kind::Rebinds,
    Kind::PythonCollection,
    Kind::Array,
    Kind::Object,
    Kind::Collection,
];

/// Compact set of [`Kind`] values.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Kinds(u8);

impl Kinds {
    pub const EMPTY: Self = Self(0);

    pub const fn of(kind: Kind) -> Self {
        Self(1 << kind as u8)
    }

    pub const fn with(self, kind: Kind) -> Self {
        Self(self.0 | Self::of(kind).0)
    }

    pub const fn without(self, kind: Kind) -> Self {
        Self(self.0 & !Self::of(kind).0)
    }

    pub const fn contains(self, kind: Kind) -> bool {
        self.0 & Self::of(kind).0 != 0
    }

    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    pub fn iter(self) -> impl Iterator<Item = Kind> {
        ALL_KINDS.into_iter().filter(move |kind| self.contains(*kind))
    }
}

pub const PYTHON_LITERALS: &[&str] = &[
    "list",
    "dictionary",
    "set",
    "list_comprehension",
    "dictionary_comprehension",
    "set_comprehension",
];
pub const PYTHON_BUILTIN_FACTORIES: &[&str] = &["dict", "list", "set"];
pub const COLLECTIONS_FACTORIES: &[&str] = &[
    "collections.defaultdict",
    "collections.Counter",
    "collections.OrderedDict",
    "collections.deque",
];
pub const COLLECTIONS_TOKENS: &[&str] = &["defaultdict", "Counter", "OrderedDict", "deque"];
pub const JS_REBINDABLE_KEYWORDS: &[&str] = &["let", "var"];
pub const JS_DECLARATION_KINDS: &[&str] = &["lexical_declaration", "variable_declaration"];
pub const ITEM_KINDS: &[&str] = &["subscript", "subscript_expression", "member_expression"];
pub const METHOD_CALLEE_KINDS: &[&str] = &["attribute", "member_expression"];
pub const CALLABLE_GLOBAL_KINDS: &[Kind] = &[Kind::PythonCollection, Kind::Array, Kind::Collection];

const PYTHON_COLLECTION_METHODS: &[&str] = &[
    "append",
    "extend",
    "insert",
    "add",
    "update",
    "setdefault",
    "pop",
    "popitem",
    "clear",
    "remove",
    "discard",
];
const ARRAY_METHODS: &[&str] = &[
    "push",
    "pop",
    "shift",
    "unshift",
    "splice",
    "sort",
    "reverse",
    "fill",
    "copyWithin",
];
const COLLECTION_METHODS: &[&str] = &["set", "delete", "clear", "add"];
const METHODS_BY_KIND: &[(Kind, &[&str])] = &[
    (Kind::PythonCollection, PYTHON_COLLECTION_METHODS),
    (Kind::Array, ARRAY_METHODS),
    (Kind::Collection, COLLECTION_METHODS),
];

pub fn methods_for(kind: Kind) -> &'static [&'static str] {
    METHODS_BY_KIND
        .iter()
        .find_map(|(candidate, methods)| (*candidate == kind).then_some(*methods))
        .unwrap_or(&[])
}

pub fn has_callable_kind(kinds: Kinds) -> bool {
    CALLABLE_GLOBAL_KINDS.iter().any(|kind| kinds.contains(*kind))
}

/// How a write reaches its module-level binding.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action<'a> {
    Reassigns,
    ChangesItem,
    Calls(&'a str),
}

impl Action<'_> {
    pub fn describe(&self) -> Cow<'_, str> {
        match self {
            Action::Reassigns => Cow::Borrowed("reassigns"),
            Action::ChangesItem => Cow::Borrowed("changes an item of"),
            Action::Calls(method) => Cow::Owned(format!("calls .{method}() on")),
        }
    }

    pub fn rebinds(&self) -> bool {
        matches!(self, Action::Reassigns)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Mutation<'a> {
    pub node: Node<'a>,
    pub name: &'a str,
    pub action: Action<'a>,
}

pub type Globals<'a> = FxHashMap<&'a str, Kinds>;

pub fn scope_of(node: Node<'_>) -> Option<Node<'_>> {
    ancestors(node)
        .into_iter()
        .find(|ancestor| SCOPE_KINDS.contains(&ancestor.kind()))
}

fn js_kind(kind: &str) -> Option<Kind> {
    match kind {
        "array" => Some(Kind::Array),
        "object" => Some(Kind::Object),
        "Map" | "Set" => Some(Kind::Collection),
        _ => None,
    }
}

fn is_python_collection(value: Option<Node<'_>>, imports: Option<&HashMap<String, String>>, text: &str) -> bool {
    let Some(value) = value else {
        return false;
    };
    if value.kind() == "call" {
        let callee = value
            .child_by_field_name("function")
            .map(|function| node_text(text, function))
            .unwrap_or("");
        return PYTHON_BUILTIN_FACTORIES.contains(&callee)
            || imports.is_some_and(|imports| {
                !imports.is_empty()
                    && qualified_callee(callee, imports)
                        .is_some_and(|qualified| COLLECTIONS_FACTORIES.contains(&qualified.as_str()))
            });
    }
    PYTHON_LITERALS.contains(&value.kind())
}

fn js_declared_kinds(declarator: Node<'_>, text: &str, rebindable: bool) -> Kinds {
    let mut value = declarator.child_by_field_name("value");
    if let Some(current) = value
        && current.kind() == "satisfies_expression"
    {
        value = named_children(current).into_iter().next();
    }
    let rebinds = Kinds::of(Kind::Rebinds);
    let Some(value) = value else {
        return if rebindable { rebinds } else { Kinds::EMPTY };
    };
    let mut kind = value.kind();
    if kind == "new_expression" {
        kind = value
            .child_by_field_name("constructor")
            .map(|constructor| node_text(text, constructor))
            .unwrap_or("");
    }
    match js_kind(kind) {
        Some(kind) if rebindable => Kinds::of(kind).with(Kind::Rebinds),
        Some(kind) => Kinds::of(kind),
        None if rebindable => rebinds,
        None => Kinds::EMPTY,
    }
}

fn python_globals<'a>(parsed: &'a ParsedFile) -> Globals<'a> {
    let text = parsed.text.as_str();
    let pairs: Vec<(Node<'a>, Option<Node<'a>>)> = top_level_statements(parsed)
        .into_iter()
        .filter(|statement| statement.kind() == "assignment")
        .filter_map(|statement| {
            let left = statement.child_by_field_name("left")?;
            (left.kind() == "identifier").then(|| (left, statement.child_by_field_name("right")))
        })
        .collect();
    let needs_imports = pairs
        .iter()
        .any(|(_, right)| right.is_some_and(|right| right.kind() == "call"))
        && text.contains("collections")
        && COLLECTIONS_TOKENS.iter().any(|token| text.contains(token));
    let imports = needs_imports.then(|| parsed.import_bindings());
    let mut globals = Globals::default();
    for (left, right) in pairs {
        if is_python_collection(right, imports.as_ref(), text) {
            globals.insert(node_text(text, left), Kinds::of(Kind::PythonCollection));
        }
    }
    globals
}

fn script_globals<'a>(parsed: &'a ParsedFile) -> Globals<'a> {
    let text = parsed.text.as_str();
    let mut globals = Globals::default();
    for statement in top_level_statements(parsed) {
        if !JS_DECLARATION_KINDS.contains(&statement.kind()) {
            continue;
        }
        let rebindable = statement
            .child(0)
            .is_some_and(|token| JS_REBINDABLE_KEYWORDS.contains(&node_text(text, token)));
        for node in named_children(statement) {
            if node.kind() != "variable_declarator" {
                continue;
            }
            let kinds = js_declared_kinds(node, text, rebindable);
            if kinds.is_empty() {
                continue;
            }
            let Some(name) = node.child_by_field_name("name") else {
                continue;
            };
            if name.kind() != "identifier" {
                continue;
            }
            globals.insert(node_text(text, name), kinds);
        }
    }
    globals
}

/// Module-level bindings a function could write to, with their declared shape.
pub fn module_globals<'a>(parsed: &'a ParsedFile) -> Option<Globals<'a>> {
    match parsed.language {
        Language::Python => Some(python_globals(parsed)),
        _ => Some(script_globals(parsed)),
    }
}

pub const BINDING_PARENTS: &[&str] = &[
    "parameters",
    "lambda_parameters",
    "pattern_list",
    "tuple_pattern",
    "list_splat_pattern",
    "as_pattern_target",
    "dictionary_splat_pattern",
    "typed_parameter",
    "formal_parameters",
    "array_pattern",
    "object_pattern",
    "pair_pattern",
    "rest_pattern",
    "assignment_pattern",
    "global_statement",
    "nonlocal_statement",
];
pub const BINDING_FIELDS: &[(&str, &str)] = &[
    ("assignment", "left"),
    ("for_statement", "left"),
    ("for_in_clause", "left"),
    ("for_in_statement", "left"),
    ("named_expression", "name"),
    ("default_parameter", "name"),
    ("typed_default_parameter", "name"),
    ("variable_declarator", "name"),
    ("required_parameter", "pattern"),
    ("optional_parameter", "pattern"),
    ("function_declaration", "name"),
    ("catch_clause", "parameter"),
    ("arrow_function", "parameter"),
];
const SHORTHAND_PATTERN: &str = "shorthand_property_identifier_pattern";

fn record_binding<'a>(
    spans: &mut FxHashMap<&'a str, Vec<(usize, usize)>>,
    node: Option<Node<'a>>,
    names: &rustc_hash::FxHashSet<&str>,
    text: &'a str,
) {
    let Some(node) = node else {
        return;
    };
    if node.kind() != "identifier" {
        return;
    }
    let name = node_text(text, node);
    if names.contains(name) {
        spans
            .entry(name)
            .or_default()
            .push((node.start_byte(), node.end_byte()));
    }
}

/// Byte spans of bindings that shadow a module-level name.
pub fn binding_spans_for<'a>(
    parsed: &'a ParsedFile,
    names: &rustc_hash::FxHashSet<&str>,
) -> FxHashMap<&'a str, Vec<(usize, usize)>> {
    let text = parsed.text.as_str();
    let mut kinds: Vec<&str> = BINDING_PARENTS.to_vec();
    kinds.extend(BINDING_FIELDS.iter().map(|(kind, _)| *kind));
    kinds.push(SHORTHAND_PATTERN);
    let nodes = parsed.nodes_of(&kinds);
    let mut spans: FxHashMap<&'a str, Vec<(usize, usize)>> = FxHashMap::default();
    for &node in &nodes {
        if node.kind() == SHORTHAND_PATTERN && node.parent().is_some() {
            record_binding(&mut spans, Some(node), names, text);
        }
    }
    for &parent in &nodes {
        if !BINDING_PARENTS.contains(&parent.kind()) {
            continue;
        }
        for child in named_children(parent) {
            record_binding(&mut spans, Some(child), names, text);
        }
    }
    for &parent in &nodes {
        let Some((_, field)) = BINDING_FIELDS.iter().find(|(kind, _)| *kind == parent.kind()) else {
            continue;
        };
        record_binding(&mut spans, parent.child_by_field_name(field), names, text);
    }
    spans
}

fn lookup<'a>(globals: &Globals<'a>, node: Option<Node<'a>>, text: &'a str) -> Option<(&'a str, Kinds)> {
    let node = node?;
    if node.kind() != "identifier" {
        return None;
    }
    globals
        .get_key_value(node_text(text, node))
        .map(|(name, kinds)| (*name, *kinds))
}

pub fn written_target<'a>(
    node: Node<'a>,
    target: Option<Node<'a>>,
    globals: &Globals<'a>,
    text: &'a str,
) -> Option<Mutation<'a>> {
    if let Some((name, kinds)) = lookup(globals, target, text)
        && kinds.contains(Kind::Rebinds)
    {
        return Some(Mutation {
            node,
            name,
            action: Action::Reassigns,
        });
    }
    let target = target?;
    if !ITEM_KINDS.contains(&target.kind()) {
        return None;
    }
    let mut root = Some(target);
    while let Some(current) = root {
        if !ITEM_KINDS.contains(&current.kind()) {
            break;
        }
        root = current
            .child_by_field_name("value")
            .or_else(|| current.child_by_field_name("object"));
    }
    let (name, kinds) = lookup(globals, root, text)?;
    (!kinds.without(Kind::Rebinds).is_empty()).then_some(Mutation {
        node,
        name,
        action: Action::ChangesItem,
    })
}

pub fn deleted_mutation<'a>(node: Node<'a>, globals: &Globals<'a>, text: &'a str) -> Option<Mutation<'a>> {
    if node.kind() == "unary_expression"
        && node
            .child_by_field_name("operator")
            .map(|operator| node_text(text, operator))
            != Some("delete")
    {
        return None;
    }
    let target = node.child_by_field_name("argument").or_else(|| node.named_child(0))?;
    let targets = if target.kind() == "expression_list" {
        named_children(target)
    } else {
        vec![target]
    };
    targets
        .into_iter()
        .find_map(|each| written_target(node, Some(each), globals, text))
}

pub fn called_mutation<'a>(node: Node<'a>, globals: &Globals<'a>, text: &'a str) -> Option<Mutation<'a>> {
    let callee = node.child_by_field_name("function")?;
    if !METHOD_CALLEE_KINDS.contains(&callee.kind()) {
        return None;
    }
    let (name, kinds) = lookup(globals, callee.child_by_field_name("object"), text)?;
    let method = callee
        .child_by_field_name("attribute")
        .or_else(|| callee.child_by_field_name("property"))?;
    let method = node_text(text, method);
    let mutating = kinds.iter().any(|kind| methods_for(kind).contains(&method));
    mutating.then_some(Mutation {
        node,
        name,
        action: Action::Calls(method),
    })
}
