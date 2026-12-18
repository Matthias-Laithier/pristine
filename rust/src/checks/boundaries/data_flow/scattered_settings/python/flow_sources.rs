use super::types::{Bindings, WRAPPER_CALLS};
use crate::checks::boundaries::data_flow::common::{
    dotted_name, py_first_non_comment, py_non_comment_children, spread_children, unwrap_parens,
};
use crate::syntax::calls::callee_of;
use crate::syntax::python_calls::{DOTTED_CALLEE, positional_arguments};
use crate::syntax::{ParsedFile, named_children};
use rustc_hash::FxHashSet;
use tree_sitter::Node;

fn is_wrapper_call(callee: &str, qualified: Option<&str>) -> bool {
    WRAPPER_CALLS.contains(&callee) || qualified.is_some_and(|qualified| WRAPPER_CALLS.contains(&qualified))
}

pub(crate) fn splat_children(node: Node<'_>) -> Vec<Node<'_>> {
    spread_children(node, "dictionary_splat", py_first_non_comment)
}

pub(crate) fn no_arg_attribute_object<'tree>(
    parsed: &ParsedFile,
    node: Node<'tree>,
    attribute: &str,
) -> Option<Node<'tree>> {
    let function = unwrap_parens(node.child_by_field_name("function"))?;
    (function.kind() == "attribute" && parsed.text_of(function.child_by_field_name("attribute")) == Some(attribute))
        .then_some(())?;
    let arguments = node.child_by_field_name("arguments")?;
    py_non_comment_children(arguments)
        .is_empty()
        .then(|| function.child_by_field_name("object"))
        .flatten()
}

fn unwrap_items_call<'tree>(parsed: &ParsedFile, node: Node<'tree>) -> Node<'tree> {
    let inner = unwrap_parens(Some(node)).unwrap_or(node);
    if inner.kind() != "call" {
        return node;
    }
    no_arg_attribute_object(parsed, inner, "items").unwrap_or(node)
}

fn wrapper_targets<'tree>(
    parsed: &ParsedFile,
    callee: &str,
    qualified: Option<&str>,
    arguments: Node<'tree>,
) -> Vec<Node<'tree>> {
    let positional: Vec<Node<'_>> = positional_arguments(&py_non_comment_children(arguments))
        .into_iter()
        .filter(|argument| argument.kind() != "dictionary_splat")
        .collect();
    let allow_multi = callee == "copy.deepcopy" || qualified == Some("copy.deepcopy");
    let mut first: Vec<Node<'tree>> = if positional.len() == 1 || (allow_multi && !positional.is_empty()) {
        vec![unwrap_items_call(parsed, positional[0])]
    } else {
        Vec::new()
    };
    first.extend(splat_children(arguments));
    first
}

fn wrapped_call_targets<'tree>(parsed: &ParsedFile, node: Node<'tree>, bindings: &Bindings) -> Vec<Node<'tree>> {
    if node.kind() != "call" {
        return Vec::new();
    }
    let callee = call_callee(parsed, node);
    let qualified = qualified_callee(&callee, bindings);
    if is_wrapper_call(&callee, qualified.as_deref()) {
        let Some(arguments) = node.child_by_field_name("arguments") else {
            return Vec::new();
        };
        return wrapper_targets(parsed, &callee, qualified.as_deref(), arguments);
    }
    no_arg_attribute_object(parsed, node, "copy").into_iter().collect()
}

fn environ_copy_children<'tree>(parsed: &ParsedFile, node: Node<'tree>, bindings: &Bindings) -> Vec<Node<'tree>> {
    match node.kind() {
        "dictionary" => splat_children(node),
        "dictionary_comprehension" => named_children(node)
            .into_iter()
            .filter(|child| child.kind() == "for_in_clause")
            .filter_map(|child| child.child_by_field_name("right"))
            .map(|right| unwrap_items_call(parsed, right))
            .collect(),
        "binary_operator" if parsed.text_of(node.child_by_field_name("operator")) == Some("|") => {
            [node.child_by_field_name("left"), node.child_by_field_name("right")]
                .into_iter()
                .flatten()
                .collect()
        }
        _ => wrapped_call_targets(parsed, node, bindings),
    }
}

fn composite_children<'tree>(parsed: &ParsedFile, node: Node<'tree>, bindings: &Bindings) -> Vec<Node<'tree>> {
    let copies = environ_copy_children(parsed, node, bindings);
    if !copies.is_empty() {
        return copies;
    }
    match node.kind() {
        "assignment" => node.child_by_field_name("right").into_iter().collect(),
        "named_expression" => node.child_by_field_name("value").into_iter().collect(),
        "boolean_operator" if parsed.text_of(node.child_by_field_name("operator")) == Some("or") => {
            [node.child_by_field_name("left"), node.child_by_field_name("right")]
                .into_iter()
                .flatten()
                .collect()
        }
        "conditional_expression" => {
            let parts = py_non_comment_children(node);
            if parts.len() >= 3 {
                vec![parts[0], parts[2]]
            } else {
                Vec::new()
            }
        }
        _ => Vec::new(),
    }
}

fn is_os_environ_expr(
    parsed: &ParsedFile,
    node: Option<Node<'_>>,
    bindings: &Bindings,
    allow_copy: bool,
    shadowed: &FxHashSet<String>,
) -> bool {
    let Some(inner) = unwrap_parens(node) else {
        return false;
    };
    if matches!(inner.kind(), "attribute" | "identifier") {
        let text = dotted_name(parsed, Some(inner));
        return !text.is_empty()
            && !shadowed.contains(text.split('.').next().unwrap_or_default())
            && qualified_callee(&text, bindings)
                .is_some_and(|qualified| matches!(qualified.as_str(), "os.environ" | "os.environb"));
    }
    allow_copy
        && environ_copy_children(parsed, inner, bindings)
            .into_iter()
            .any(|child| is_os_environ_expr(parsed, Some(child), bindings, true, shadowed))
}

pub(crate) fn is_env_source_expr(
    parsed: &ParsedFile,
    node: Option<Node<'_>>,
    bindings: &Bindings,
    active: &FxHashSet<String>,
    has_os: bool,
    shadowed: &FxHashSet<String>,
) -> bool {
    let Some(inner) = unwrap_parens(node) else {
        return false;
    };
    (inner.kind() == "identifier" && active.contains(parsed.node_text(inner)))
        || (has_os && is_os_environ_expr(parsed, Some(inner), bindings, true, shadowed))
        || composite_children(parsed, inner, bindings)
            .into_iter()
            .any(|child| is_env_source_expr(parsed, Some(child), bindings, active, has_os, shadowed))
}

pub(crate) fn call_callee(parsed: &ParsedFile, node: Node<'_>) -> String {
    let callee = dotted_name(parsed, node.child_by_field_name("function"));
    if callee.is_empty() {
        callee_of(&parsed.text, node).to_string()
    } else {
        callee
    }
}

pub(crate) fn qualified_callee(callee: &str, bindings: &Bindings) -> Option<String> {
    let (head, rest) = callee.split_once('.').unwrap_or((callee, ""));
    let base = bindings.get(head)?;
    let mut bytes = head.bytes();
    let identifier = bytes
        .next()
        .is_some_and(|byte| byte == b'_' || byte.is_ascii_alphabetic())
        && bytes.all(|byte| byte == b'_' || byte.is_ascii_alphanumeric());
    if !callee.contains('.') && identifier {
        return Some(base.clone());
    }
    DOTTED_CALLEE.is_match(callee).then(|| format!("{base}.{rest}"))
}
