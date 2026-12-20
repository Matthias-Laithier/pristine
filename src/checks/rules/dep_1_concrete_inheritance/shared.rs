use std::collections::HashMap;

use tree_sitter::Node;

use crate::checks::composition::oop_and_imports::class_syntax::{methods, python_docstring};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::{ParsedFile, line_of, named_children};

pub(super) const CHECK_ID: &str = "DEP-1";
pub(super) const MIN_CLASSES: usize = 2;
pub(super) const MESSAGE: &str = "class '{name}' subclasses concrete '{base}' and overrides '{method}'; wrap the base in a new class that delegates to it";
const MIN_STATEMENTS: usize = 2;

pub(super) type Classes<'a> = HashMap<&'a str, Node<'a>>;
pub(super) type Candidates<'a> = Vec<(&'a str, Node<'a>, &'a str)>;
pub(super) type Counts<'a> = HashMap<&'a str, usize>;
type Concrete = fn(&ParsedFile, Node<'_>, &str) -> bool;

pub(super) struct Model {
    pub(super) concrete: Concrete,
    pub(super) python: bool,
}

pub(super) fn is_stub(body: &[Node<'_>], kinds: &[&str], values: &[&str], allow_bare: bool) -> bool {
    let [statement] = body else {
        return body.is_empty();
    };
    let inner = named_children(*statement).first().copied();
    let constant = statement.kind() == "return_statement" && inner.is_none_or(|node| values.contains(&node.kind()));
    let bare = allow_bare
        && statement.kind() == "expression_statement"
        && inner.is_some_and(|node| kinds.contains(&node.kind()));
    kinds.contains(&statement.kind()) || constant || bare
}

pub(super) fn statements(method: Node<'_>, python: bool) -> Vec<Node<'_>> {
    let Some(body) = method.child_by_field_name("body") else {
        return Vec::new();
    };
    named_children(body)
        .into_iter()
        .filter(|node| {
            if python {
                !python_docstring(*node)
            } else {
                node.kind() != "comment"
            }
        })
        .collect()
}

fn override_method<'a>(parsed: &'a ParsedFile, base_node: Node<'a>, node: Node<'a>, python: bool) -> Option<&'a str> {
    let inherited = methods(parsed, base_node, python);
    let replaced = methods(parsed, node, python);
    replaced
        .iter()
        .filter(|(name, _)| {
            inherited
                .get(**name)
                .is_some_and(|method| statements(*method, python).len() >= MIN_STATEMENTS)
        })
        .map(|(name, _)| *name)
        .min()
}

fn candidate_finding(
    parsed: &ParsedFile,
    classes: &Classes<'_>,
    counts: &Counts<'_>,
    (name, node, base): (&str, Node<'_>, &str),
    model: &Model,
) -> Option<Finding> {
    let unique = counts.get(base).copied().unwrap_or(0) == 1;
    let base_node = classes.get(base).copied().filter(|_| unique)?;
    if !(model.concrete)(parsed, base_node, base) {
        return None;
    }
    let method = override_method(parsed, base_node, node, model.python)?;
    let message = MESSAGE
        .replace("{name}", name)
        .replace("{base}", base)
        .replace("{method}", method);
    Some(Finding::code(
        parsed.path.clone(),
        line_of(node),
        CHECK_ID,
        Severity::Warning,
        message,
    ))
}

pub(super) fn report(
    parsed: &ParsedFile,
    classes: &Classes<'_>,
    candidates: &Candidates<'_>,
    counts: &Counts<'_>,
    model: &Model,
) -> Vec<Finding> {
    candidates
        .iter()
        .copied()
        .filter_map(|candidate| candidate_finding(parsed, classes, counts, candidate, model))
        .collect()
}
