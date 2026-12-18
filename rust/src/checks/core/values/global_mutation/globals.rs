use std::collections::HashMap;

use tree_sitter::Node;

use super::model::{Globals, Kind, Kinds};
use crate::syntax::parsing::top_level_statements;
use crate::syntax::python_calls::qualified_callee;
use crate::syntax::{Language, ParsedFile, named_children, node_text};

const PYTHON_LITERALS: &[&str] = &[
    "list",
    "dictionary",
    "set",
    "list_comprehension",
    "dictionary_comprehension",
    "set_comprehension",
];
const PYTHON_BUILTIN_FACTORIES: &[&str] = &["dict", "list", "set"];
const COLLECTIONS_FACTORIES: &[&str] = &[
    "collections.defaultdict",
    "collections.Counter",
    "collections.OrderedDict",
    "collections.deque",
];
const COLLECTIONS_TOKENS: &[&str] = &["defaultdict", "Counter", "OrderedDict", "deque"];
const JS_REBINDABLE_KEYWORDS: &[&str] = &["let", "var"];
const JS_DECLARATION_KINDS: &[&str] = &["lexical_declaration", "variable_declaration"];

fn is_python_collection(value: Option<Node<'_>>, imports: Option<&HashMap<String, String>>, text: &str) -> bool {
    let Some(value) = value else {
        return false;
    };
    if value.kind() != "call" {
        return PYTHON_LITERALS.contains(&value.kind());
    }
    let callee = value
        .child_by_field_name("function")
        .map(|function| node_text(text, function))
        .unwrap_or("");
    if PYTHON_BUILTIN_FACTORIES.contains(&callee) {
        return true;
    }
    imports.is_some_and(|imports| {
        !imports.is_empty()
            && qualified_callee(callee, imports)
                .is_some_and(|qualified| COLLECTIONS_FACTORIES.contains(&qualified.as_str()))
    })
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
    let kind = match kind {
        "array" => Kind::Array,
        "object" => Kind::Object,
        "Map" | "Set" => Kind::Collection,
        _ if rebindable => return rebinds,
        _ => return Kinds::EMPTY,
    };
    let kinds = Kinds::of(kind);
    if rebindable { kinds.with(Kind::Rebinds) } else { kinds }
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
    let calls = pairs
        .iter()
        .any(|(_, right)| right.is_some_and(|right| right.kind() == "call"));
    let collections = text.contains("collections") && COLLECTIONS_TOKENS.iter().any(|token| text.contains(token));
    let imports = (calls && collections).then(|| parsed.import_bindings());
    let mut globals = Globals::default();
    for (left, right) in pairs {
        if is_python_collection(right, imports.as_ref(), text) {
            globals.insert(node_text(text, left), Kinds::of(Kind::PythonCollection));
        }
    }
    globals
}

fn declare_script_globals<'a>(text: &'a str, statement: Node<'a>, rebindable: bool, globals: &mut Globals<'a>) {
    for declarator in named_children(statement) {
        let Some(name) = declarator
            .child_by_field_name("name")
            .filter(|name| name.kind() == "identifier")
        else {
            continue;
        };
        let kinds = js_declared_kinds(declarator, text, rebindable);
        if !kinds.is_empty() {
            globals.insert(node_text(text, name), kinds);
        }
    }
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
        declare_script_globals(text, statement, rebindable, &mut globals);
    }
    globals
}

pub(super) fn module_globals<'a>(parsed: &'a ParsedFile) -> Globals<'a> {
    match parsed.language {
        Language::Python => python_globals(parsed),
        _ => script_globals(parsed),
    }
}
