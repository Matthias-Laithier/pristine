use tree_sitter::Node;

use super::{for_each_named_child, is_async_definition, text_of};

fn parameter_kind<'a>(child: Node<'a>) -> &'a str {
    match child.kind() {
        "typed_parameter" if child.named_child_count() > 0 => child.named_child(0).map_or("", |inner| inner.kind()),
        "typed_parameter" => "",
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
    for_each_named_child(parameters, |child| match parameter_kind(child) {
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
    });
    (counts[0], counts[1], counts[2], counts[3], counts[4])
}

pub fn default_expressions<'a>(parameters: Node<'a>) -> Vec<Node<'a>> {
    let mut defaults = Vec::new();
    for_each_named_child(parameters, |child| {
        if matches!(child.kind(), "default_parameter" | "typed_default_parameter")
            && let Some(value) = child.child_by_field_name("value")
        {
            defaults.push(value);
        }
    });
    defaults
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
    let mut names = Vec::new();
    for_each_named_child(parameters, |child| {
        if !matches!(child.kind(), "positional_separator" | "keyword_separator")
            && let Some(name) = parameter_name_in(text, child)
        {
            names.push(name);
        }
    });
    names
}

fn first_named_matching<'a>(node: Node<'a>, predicate: impl Fn(Node<'a>) -> bool) -> Option<Node<'a>> {
    let mut found = None;
    for_each_named_child(node, |child| {
        if found.is_none() && predicate(child) {
            found = Some(child);
        }
    });
    found
}

fn parameter_name_in(text: &str, node: Node<'_>) -> Option<String> {
    match node.kind() {
        "identifier" => Some(text_of(text, node).to_string()),
        "default_parameter" | "typed_default_parameter" => node
            .child_by_field_name("name")
            .map(|name| text_of(text, name).to_string()),
        "typed_parameter" => first_named_matching(node, |child| {
            matches!(
                child.kind(),
                "identifier" | "list_splat_pattern" | "dictionary_splat_pattern"
            )
        })
        .and_then(|inner| parameter_name_in(text, inner)),
        "list_splat_pattern" | "dictionary_splat_pattern" => {
            first_named_matching(node, |child| child.kind() == "identifier").map(|name| text_of(text, name).to_string())
        }
        _ => None,
    }
}
