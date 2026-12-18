use std::collections::BTreeSet;
use std::sync::LazyLock;

use memchr::memmem;
use tree_sitter::{Node, Tree};

use crate::imports::python_statements::parse_python_ast;

use super::super::python_dump::{expression_name, named_children, statement_nodes, text_of, unwrap_decorated};
use super::{ExtractedType, MIN_FIELDS};

const MODEL_BASES: &[&str] = &["BaseModel", "TypedDict"];
const SKIP_BASES: &[&str] = &["BaseModel", "TypedDict", "Generic", "Protocol", "object"];
const TYPE_MARKERS: &[&str] = &["BaseModel", "dataclass", "TypedDict"];
const DECORATOR_KIND: &str = "decorator";

static PY_CLASS: LazyLock<memmem::Finder<'static>> = LazyLock::new(|| memmem::Finder::new("class "));

fn has_marker(text: &str) -> bool {
    PY_CLASS.find(text.as_bytes()).is_some() && TYPE_MARKERS.iter().any(|marker| text.contains(marker))
}

fn is_dataclass(text: &str, wrapper: Option<Node<'_>>) -> bool {
    let Some(wrapper) = wrapper else {
        return false;
    };
    named_children(wrapper)
        .into_iter()
        .filter(|child| child.kind() == DECORATOR_KIND)
        .filter_map(|decorator| named_children(decorator).into_iter().next())
        .any(|decorator| {
            let target = if decorator.kind() == "call" {
                decorator.child_by_field_name("function").unwrap_or(decorator)
            } else {
                decorator
            };
            expression_name(text, target).as_deref() == Some("dataclass")
        })
}

fn class_bases(text: &str, class: Node<'_>, wrapper: Option<Node<'_>>) -> (bool, BTreeSet<String>) {
    let names: Vec<String> = class
        .child_by_field_name("superclasses")
        .map(|superclasses| {
            named_children(superclasses)
                .into_iter()
                .filter(|base| base.kind() != "keyword_argument")
                .filter_map(|base| expression_name(text, base))
                .collect()
        })
        .unwrap_or_default();
    if names.iter().any(|name| name == "BaseSettings") {
        return (false, BTreeSet::new());
    }
    let model = is_dataclass(text, wrapper) || names.iter().any(|name| MODEL_BASES.contains(&name.as_str()));
    (
        model,
        names
            .into_iter()
            .filter(|name| !SKIP_BASES.contains(&name.as_str()))
            .collect(),
    )
}

fn assignment_name(text: &str, statement: Node<'_>) -> Option<String> {
    let assignment = if statement.kind() == "expression_statement" {
        named_children(statement).into_iter().next()?
    } else {
        statement
    };
    if assignment.kind() != "assignment" {
        return None;
    }
    let left = assignment
        .child_by_field_name("left")
        .filter(|left| left.kind() == "identifier")?;
    let name = text_of(text, left);
    if name.starts_with('_') || name == "model_config" {
        return None;
    }
    let annotation = assignment
        .child_by_field_name("type")
        .and_then(|node| expression_name(text, node));
    (annotation.as_deref() != Some("ClassVar")).then(|| name.to_string())
}

fn class_record(text: &str, statement: Node<'_>) -> Option<ExtractedType> {
    let wrapper = (statement.kind() == "decorated_definition").then_some(statement);
    let class = unwrap_decorated(statement);
    if class.kind() != "class_definition" {
        return None;
    }
    let (model, bases) = class_bases(text, class, wrapper);
    if !model {
        return None;
    }
    let fields: BTreeSet<String> = class
        .child_by_field_name("body")
        .map(|block| {
            statement_nodes(block)
                .into_iter()
                .filter_map(|node| assignment_name(text, node))
                .collect()
        })
        .unwrap_or_default();
    if fields.len() < MIN_FIELDS {
        return None;
    }
    Some(ExtractedType {
        name: text_of(text, class.child_by_field_name("name")?).to_string(),
        line: class.start_position().row + 1,
        fields,
        bases,
    })
}

pub(super) fn extract_python_tree(text: &str, tree: &Tree) -> Vec<ExtractedType> {
    if !has_marker(text) {
        return Vec::new();
    }
    named_children(tree.root_node())
        .into_iter()
        .filter_map(|statement| class_record(text, statement))
        .collect()
}

pub fn extract_python_types(text: &str) -> Vec<ExtractedType> {
    let Some(tree) = has_marker(text).then(|| parse_python_ast(text)).flatten() else {
        return Vec::new();
    };
    extract_python_tree(text, &tree)
}
