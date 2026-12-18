use super::Bindings;
use crate::clients::syntax::qualified_callee;
use crate::syntax::calls::callee_of;
use crate::syntax::{ParsedFile, named_children};
use tree_sitter::Node;

const RAW_DICT_TYPES: &[&str] = &["dict", "Dict", "Mapping", "MutableMapping"];
const CONTAINER_WRAPPERS: &[&str] = &["Optional", "Union", "Annotated", "list", "List", "Sequence", "Iterable"];
const DEPENDENCY_CALLS: &[&str] = &["Depends", "Security"];
const WRAPPER_KINDS: &[&str] = &["type", "parenthesized_expression", "binary_operator", "union_type"];

pub(super) fn parameter_name_and_type<'a, 'tree>(
    parsed: &'a ParsedFile,
    param: Node<'tree>,
) -> (&'a str, Option<Node<'tree>>) {
    match param.kind() {
        "typed_parameter" => (
            named_children(param)
                .into_iter()
                .find(|child| child.kind() == "identifier")
                .map(|node| parsed.node_text(node))
                .unwrap_or(""),
            param.child_by_field_name("type"),
        ),
        "typed_default_parameter" => (
            parsed.text_of(param.child_by_field_name("name")).unwrap_or(""),
            param.child_by_field_name("type"),
        ),
        _ => ("", None),
    }
}

fn is_dependency_call(parsed: &ParsedFile, call: Node<'_>, bindings: Option<&Bindings>) -> bool {
    let callee = callee_of(&parsed.text, call);
    DEPENDENCY_CALLS.contains(&callee.rsplit('.').next().unwrap_or(""))
        || bindings
            .and_then(|bindings| qualified_callee(&callee, bindings))
            .is_some_and(|qualified| DEPENDENCY_CALLS.contains(&qualified.rsplit('.').next().unwrap_or("")))
}

pub(super) fn is_dependency_param(
    parsed: &ParsedFile,
    param: Node<'_>,
    annotation: Option<Node<'_>>,
    bindings: &Bindings,
) -> bool {
    let default = param
        .child_by_field_name("value")
        .filter(|_| param.kind() == "typed_default_parameter");
    default.is_some_and(|default| default.kind() == "call" && is_dependency_call(parsed, default, Some(bindings)))
        || annotation.is_some_and(|annotation| {
            crate::syntax::parsing::typed_subtree_nodes(annotation, &["call"])
                .into_iter()
                .any(|call| is_dependency_call(parsed, call, Some(bindings)))
                || {
                    let text = parsed.node_text(annotation);
                    text.contains("Depends(") || text.contains("Security(")
                }
        })
}

fn container_parts<'a, 'tree>(parsed: &'a ParsedFile, node: Node<'tree>) -> Option<(&'a str, Vec<Node<'tree>>)>
where
    'a: 'tree,
{
    match node.kind() {
        "generic_type" => {
            let children = named_children(node);
            let head = parsed.node_text(*children.first()?).rsplit('.').next().unwrap_or("");
            let args = children.get(1).map_or_else(Vec::new, |holder| named_children(*holder));
            Some((head, args))
        }
        "subscript" => {
            let head = parsed.text_of(node.child_by_field_name("value"))?;
            let args = parsed.child_nodes_by_field(node, "subscript");
            Some((head.rsplit('.').next().unwrap_or(""), args))
        }
        _ => None,
    }
}

fn expand_node<'a, 'tree>(parsed: &'a ParsedFile, node: Node<'tree>) -> (bool, Vec<Node<'tree>>)
where
    'a: 'tree,
{
    if WRAPPER_KINDS.contains(&node.kind()) {
        return (false, named_children(node));
    }
    if let Some((head, args)) = container_parts(parsed, node) {
        return match head {
            head if RAW_DICT_TYPES.contains(&head) => (true, Vec::new()),
            "Annotated" => (false, args.into_iter().take(1).collect()),
            head if CONTAINER_WRAPPERS.contains(&head) => (false, args),
            _ => (false, Vec::new()),
        };
    }
    let tail = parsed
        .text_of(Some(node))
        .unwrap_or("")
        .rsplit('.')
        .next()
        .unwrap_or("");
    (RAW_DICT_TYPES.contains(&tail), Vec::new())
}

pub(super) fn contains_raw_dict(parsed: &ParsedFile, type_node: Option<Node<'_>>) -> bool {
    let mut pending: Vec<Node<'_>> = type_node.into_iter().collect();
    while let Some(node) = pending.pop() {
        let (is_raw, next) = expand_node(parsed, node);
        if is_raw {
            return true;
        }
        pending.extend(next);
    }
    false
}
