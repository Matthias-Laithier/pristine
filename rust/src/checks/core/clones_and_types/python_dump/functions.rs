use rustc_hash::FxHashSet;
use tree_sitter::Node;

use super::{CLASS_KIND, FUNCTION_KIND};
use super::{
    body_block, expression_name, for_each_named_child, nested_statements, statement_nodes, text_of, unwrap_decorated,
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
    let Some(superclasses) = (class.kind() == CLASS_KIND)
        .then(|| class.child_by_field_name("superclasses"))
        .flatten()
    else {
        return false;
    };
    let mut found = false;
    for_each_named_child(superclasses, |base| {
        if !found && base.kind() != "keyword_argument" && expression_name(text, base).as_deref() == Some("Protocol") {
            found = true;
        }
    });
    found
}

fn is_str_constant(text: &str, node: Node<'_>) -> bool {
    let raw = text_of(text, node);
    let prefix = raw.find(['\'', '"']).map_or("", |index| &raw[..index]);
    !prefix.bytes().any(|byte| matches!(byte, b'b' | b'B' | b'f' | b'F'))
}

pub fn is_docstring_statement(text: &str, node: Node<'_>) -> bool {
    let candidate = if node.kind() == "expression_statement" {
        let Some(inner) = (node.named_child_count() > 0).then(|| node.named_child(0)).flatten() else {
            return false;
        };
        inner
    } else {
        node
    };
    match candidate.kind() {
        "docstring" => true,
        "string" => is_str_constant(text, candidate),
        "concatenated_string" => all_str_constants(text, candidate),
        _ => false,
    }
}

fn all_str_constants(text: &str, node: Node<'_>) -> bool {
    let mut all_const = true;
    for_each_named_child(node, |child| {
        all_const &= child.kind() != "string" || is_str_constant(text, child);
    });
    all_const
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
