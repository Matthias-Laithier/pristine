use rustc_hash::FxHashSet;
use tree_sitter::Node;

use super::{CLASS_KIND, FUNCTION_KIND};
use super::{
    body_block, expression_name, is_async_definition, named_children, nested_statements, statement_nodes, text_of,
    unwrap_decorated,
};

#[derive(Clone, Copy)]
pub struct FunctionRef<'a> {
    pub definition: Node<'a>,
    pub wrapper: Option<Node<'a>>,
}

pub fn walk_functions<'a>(text: &str, root: Node<'a>, lines: Option<&FxHashSet<usize>>) -> Vec<FunctionRef<'a>> {
    let mut found = Vec::new();
    let mut pending: Vec<Node<'a>> = statement_nodes(root);
    pending.reverse();
    while let Some(node) = pending.pop() {
        let definition = unwrap_decorated(node);
        if definition.kind() == CLASS_KIND && is_protocol_class(text, definition) {
            continue;
        }
        if definition.kind() == FUNCTION_KIND {
            collect_function(definition, node, lines, &mut found);
            continue;
        }
        let mut nested = nested_statements(definition);
        nested.reverse();
        pending.extend(nested);
    }
    found
}

fn collect_function<'a>(
    definition: Node<'a>,
    node: Node<'a>,
    lines: Option<&FxHashSet<usize>>,
    found: &mut Vec<FunctionRef<'a>>,
) {
    let line = definition.start_position().row + 1;
    if lines.is_none_or(|wanted| wanted.contains(&line)) {
        found.push(FunctionRef {
            definition,
            wrapper: (node != definition).then_some(node),
        });
    }
}

pub fn is_protocol_class(text: &str, class: Node<'_>) -> bool {
    class.kind() == CLASS_KIND
        && class.child_by_field_name("superclasses").is_some_and(|superclasses| {
            named_children(superclasses)
                .into_iter()
                .filter(|base| base.kind() != "keyword_argument")
                .any(|base| expression_name(text, base).as_deref() == Some("Protocol"))
        })
}

fn is_str_constant(text: &str, node: Node<'_>) -> bool {
    let raw = text_of(text, node);
    let prefix = raw
        .find(['\'', '"'])
        .map_or("", |index| &raw[..index])
        .to_ascii_lowercase();
    !prefix.contains('b') && !prefix.contains('f')
}

pub fn is_docstring_statement(text: &str, node: Node<'_>) -> bool {
    let candidate = if node.kind() == "expression_statement" {
        match named_children(node).into_iter().next() {
            Some(inner) => inner,
            None => return false,
        }
    } else {
        node
    };
    match candidate.kind() {
        "docstring" => true,
        "string" => is_str_constant(text, candidate),
        "concatenated_string" => named_children(candidate)
            .into_iter()
            .filter(|child| child.kind() == "string")
            .all(|child| is_str_constant(text, child)),
        _ => false,
    }
}

pub fn body_statements<'a>(text: &str, function: Node<'a>) -> Vec<Node<'a>> {
    let Some(block) = body_block(function) else {
        return Vec::new();
    };
    let mut statements = statement_nodes(block);
    if statements
        .first()
        .is_some_and(|first| is_docstring_statement(text, *first))
    {
        statements.remove(0);
    }
    statements
}

fn parameter_kind<'a>(child: Node<'a>) -> &'a str {
    match child.kind() {
        "typed_parameter" => named_children(child).first().map_or("", |inner| inner.kind()),
        other => other,
    }
}

fn argument_slot(positional_separator: bool, star: bool) -> usize {
    match (positional_separator, star) {
        (true, true) => 3,
        (true, false) => 1,
        (false, _) => 0,
    }
}

fn parameter_counts(parameters: Node<'_>) -> (usize, usize, usize, usize, usize) {
    let mut counts = [0usize; 5];
    let mut positional_separator = false;
    let mut star = false;
    let mut kwarg_seen = false;
    for child in named_children(parameters) {
        match parameter_kind(child) {
            "positional_separator" => positional_separator = true,
            "keyword_separator" => star = true,
            "list_splat_pattern" => {
                counts[2] = 1;
                star = true;
            }
            "dictionary_splat_pattern" => {
                counts[4] = 1;
                kwarg_seen = true;
            }
            _ if !kwarg_seen => counts[argument_slot(positional_separator, star)] += 1,
            _ => {}
        }
    }
    (counts[0], counts[1], counts[2], counts[3], counts[4])
}

pub fn default_expressions<'a>(parameters: Node<'a>) -> Vec<Node<'a>> {
    named_children(parameters)
        .into_iter()
        .filter(|child| matches!(child.kind(), "default_parameter" | "typed_default_parameter"))
        .filter_map(|child| child.child_by_field_name("value"))
        .collect()
}

pub fn signature_header(node: Node<'_>) -> String {
    let counts = node
        .child_by_field_name("parameters")
        .map(parameter_counts)
        .unwrap_or((0, 0, 0, 0, 0));
    let kind = if is_async_definition(node) { "async" } else { "sync" };
    format!(
        "{kind}:{}:{}:{}:{}:{}",
        counts.0, counts.1, counts.2, counts.3, counts.4
    )
}

pub fn parameter_names(text: &str, function: Node<'_>) -> Vec<String> {
    let Some(parameters) = function.child_by_field_name("parameters") else {
        return Vec::new();
    };
    named_children(parameters)
        .into_iter()
        .filter(|child| !matches!(child.kind(), "positional_separator" | "keyword_separator"))
        .filter_map(|child| parameter_name_in(text, child))
        .collect()
}

fn parameter_name_in(text: &str, node: Node<'_>) -> Option<String> {
    match node.kind() {
        "identifier" => Some(text_of(text, node).to_string()),
        "default_parameter" | "typed_default_parameter" => node
            .child_by_field_name("name")
            .map(|name| text_of(text, name).to_string()),
        "typed_parameter" => named_children(node)
            .into_iter()
            .find(|child| {
                matches!(
                    child.kind(),
                    "identifier" | "list_splat_pattern" | "dictionary_splat_pattern"
                )
            })
            .and_then(|inner| parameter_name_in(text, inner)),
        "list_splat_pattern" | "dictionary_splat_pattern" => named_children(node)
            .into_iter()
            .find(|child| child.kind() == "identifier")
            .map(|name| text_of(text, name).to_string()),
        _ => None,
    }
}
