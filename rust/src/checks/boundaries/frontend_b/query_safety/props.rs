use super::{
    FUNCTION_KINDS, FxHashMap, FxHashSet, IDENT_KINDS, Names, Node, ParsedFile, Props, named_children, outer_nodes,
    subtree, text, trim_quotes,
};
fn object_prop<'a>(parsed: &'a ParsedFile, child: Node<'a>) -> Option<(&'a str, Node<'a>)> {
    let value = match child.kind() {
        "pair" => child.child_by_field_name("value")?,
        "shorthand_property_identifier" | "method_definition" => child,
        _ => return None,
    };
    let key_node = child
        .child_by_field_name("key")
        .or_else(|| child.child_by_field_name("name"))
        .unwrap_or(child);
    let key = text(parsed, Some(key_node));
    Some((
        if key_node.kind() == "string" {
            trim_quotes(key)
        } else {
            key
        },
        value,
    ))
}

pub(super) fn object_props<'a>(parsed: &'a ParsedFile, object: Node<'a>) -> (Props<'a>, bool) {
    let mut props = FxHashMap::default();
    let mut spread = false;
    for child in named_children(object) {
        if child.kind() == "spread_element" {
            spread = true;
        } else if let Some((key, value)) = object_prop(parsed, child) {
            props.insert(key, value);
        }
    }
    (props, spread)
}

fn queue_pattern_children<'a>(current: Node<'a>, pending: &mut Vec<Node<'a>>) {
    let field = match current.kind() {
        "required_parameter" | "optional_parameter" => Some("pattern"),
        "pair_pattern" => Some("value"),
        "assignment_pattern" | "object_assignment_pattern" => Some("left"),
        _ => None,
    };
    if let Some(child) = field.and_then(|field| current.child_by_field_name(field)) {
        pending.push(child);
    } else if matches!(
        current.kind(),
        "rest_pattern" | "rest_parameter" | "object_pattern" | "array_pattern" | "formal_parameters"
    ) {
        pending.extend(named_children(current));
    }
}

pub(super) fn pattern_names<'a>(parsed: &'a ParsedFile, roots: &[Option<Node<'a>>]) -> Names<'a> {
    let mut names = FxHashSet::default();
    let mut pending: Vec<Node<'a>> = roots.iter().filter_map(|node| *node).collect();
    while let Some(current) = pending.pop() {
        if matches!(current.kind(), "identifier" | "shorthand_property_identifier_pattern") {
            names.insert(text(parsed, Some(current)));
        } else {
            queue_pattern_children(current, &mut pending);
        }
    }
    names.retain(|name| !name.is_empty());
    names
}

fn is_callee_root(node: Node<'_>) -> bool {
    let mut current = node;
    while let Some(parent) = current.parent().filter(|parent| parent.kind() == "member_expression") {
        if parent.child_by_field_name("object") != Some(current) {
            break;
        }
        current = parent;
    }
    current.parent().is_some_and(|parent| {
        parent.kind() == "call_expression" && parent.child_by_field_name("function") == Some(current)
    })
}

pub(super) fn refs<'a>(parsed: &'a ParsedFile, node: Node<'a>, skip_callees: bool) -> Names<'a> {
    subtree(node)
        .into_iter()
        .filter(|current| IDENT_KINDS.contains(&current.kind()) && (!skip_callees || !is_callee_root(*current)))
        .map(|current| text(parsed, Some(current)))
        .collect()
}

pub(super) fn bound_names<'a>(parsed: &'a ParsedFile, call: Node<'a>) -> Names<'a> {
    let holder = outer_nodes(
        call,
        &[
            "parenthesized_expression",
            "member_expression",
            "non_null_expression",
            "as_expression",
        ],
    )
    .parent();
    holder
        .filter(|node| node.kind() == "variable_declarator")
        .map(|node| pattern_names(parsed, &[node.child_by_field_name("name")]))
        .unwrap_or_default()
}

pub(super) fn first_object_props<'a>(parsed: &'a ParsedFile, call: Node<'a>) -> Option<Props<'a>> {
    let args = call.child_by_field_name("arguments")?;
    let first = args.named_child(0).filter(|first| first.kind() == "object")?;
    Some(object_props(parsed, first).0)
}

pub(super) fn fn_local_patterns<'a>(function: Node<'a>) -> Vec<Option<Node<'a>>> {
    let mut patterns = Vec::new();
    for current in subtree(function) {
        if matches!(current.kind(), "variable_declarator" | "function_declaration") {
            patterns.push(current.child_by_field_name("name"));
        } else if FUNCTION_KINDS.contains(&current.kind()) {
            patterns.push(current.child_by_field_name("parameter"));
            patterns.push(current.child_by_field_name("parameters"));
        } else if current.kind() == "catch_clause" {
            patterns.push(current.child_by_field_name("parameter"));
        }
    }
    patterns
}
