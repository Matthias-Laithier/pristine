use super::{Bindings, error};
use crate::reports::findings::Finding;
use crate::syntax::calls::callee_of;
use crate::syntax::parsing::compact_text;
use crate::syntax::{ParsedFile, named_children};
use tree_sitter::Node;

const UNVALIDATED_CALLEES: &str = "JSON.parse localStorage.getItem window.localStorage.getItem \
                                   globalThis.localStorage.getItem sessionStorage.getItem window.sessionStorage.getItem \
                                   globalThis.sessionStorage.getItem searchParams.get URLSearchParams.get Object.fromEntries \
                                   useLoaderData useRouteLoaderData";
const UNVALIDATED_PROPERTIES: &[&str] = &["history.state", "window.history.state", "globalThis.history.state"];
const UNVALIDATED_METHODS: &[&str] = &["json", "text", "formData"];
const SAFE_TARGETS: &[&str] = &["unknown", "any", "const"];
const ASSERTION_PARTS: usize = 2;
const ZOD_FIX: &str = "parse external data through a Zod schema (Schema.parse(...)) instead of trusting its type";

pub(super) fn unwrap_script_expr<'a>(mut node: Option<Node<'a>>) -> Option<Node<'a>> {
    loop {
        let current = node?;
        node = match current.kind() {
            "parenthesized_expression" | "await_expression" | "as_expression" => {
                named_children(current).into_iter().next()
            }
            "type_assertion" => named_children(current).into_iter().last(),
            _ => return Some(current),
        };
    }
}

fn call_boundary_source(parsed: &ParsedFile, expression: Node<'_>) -> Option<String> {
    let callee = callee_of(&parsed.text, expression);
    if UNVALIDATED_CALLEES
        .split(' ')
        .any(|candidate| candidate == callee.as_ref())
        || callee.ends_with(".searchParams.get")
    {
        return Some(callee.into_owned());
    }
    let method = callee.rsplit('.').next().unwrap_or("");
    let unvalidated_method = callee.as_bytes().contains(&b'.') && UNVALIDATED_METHODS.contains(&method);
    let has_arguments = expression
        .child_by_field_name("arguments")
        .is_some_and(|args| named_children(args).iter().any(|child| child.kind() != "comment"));
    (unvalidated_method && !has_arguments).then(|| callee.into_owned())
}

pub(super) fn boundary_source(parsed: &ParsedFile, node: Option<Node<'_>>) -> Option<String> {
    let expression = unwrap_script_expr(node)?;
    match expression.kind() {
        "member_expression" => {
            let dotted = compact_text(&parsed.text, Some(expression));
            UNVALIDATED_PROPERTIES
                .contains(&dotted.as_ref())
                .then(|| dotted.into_owned())
        }
        "call_expression" => call_boundary_source(parsed, expression),
        _ => None,
    }
}

fn usable_target(target: &str) -> bool {
    !target.is_empty() && !SAFE_TARGETS.contains(&target)
}

fn assertion_target<'a>(parsed: &'a ParsedFile, node: Node<'a>) -> Option<(Node<'a>, String)> {
    let named = named_children(node);
    if named.len() < ASSERTION_PARTS {
        return None;
    }
    let (expression, mut target_node) = if node.kind() == "as_expression" {
        (named[0], *named.last()?)
    } else {
        (*named.last()?, named[0])
    };
    if target_node.kind() == "type_arguments" && target_node.named_child_count() > 0 {
        target_node = target_node.named_child(0)?;
    }
    let target = parsed.text_of(Some(target_node)).unwrap_or("").trim().to_string();
    usable_target(&target).then_some((expression, target))
}

fn expression_source(parsed: &ParsedFile, expression: Node<'_>, raw_vars: &Bindings) -> Option<String> {
    boundary_source(parsed, Some(expression)).or_else(|| {
        let unwrapped = unwrap_script_expr(Some(expression)).filter(|node| node.kind() == "identifier")?;
        raw_vars.get(parsed.node_text(unwrapped)).cloned()
    })
}

pub(super) fn assertion_finding(parsed: &ParsedFile, node: Node<'_>, raw_vars: &Bindings) -> Option<Finding> {
    let (expression, target) = assertion_target(parsed, node)?;
    let source = expression_source(parsed, expression, raw_vars)?;
    let label = if UNVALIDATED_PROPERTIES.contains(&source.as_str()) {
        source
    } else {
        format!("{source}()")
    };
    Some(error(
        parsed,
        node,
        format!("asserts type '{target}' on unvalidated '{label}'; {ZOD_FIX}"),
    ))
}

pub(super) fn annotated_variable_finding(parsed: &ParsedFile, node: Node<'_>) -> Option<Finding> {
    let type_node = node.child_by_field_name("type")?;
    let source = boundary_source(parsed, node.child_by_field_name("value"))?;
    if source != "JSON.parse" && !source.ends_with(".json") {
        return None;
    }
    let target = parsed
        .text_of(Some(type_node))
        .unwrap_or("")
        .trim_start_matches(':')
        .trim();
    usable_target(target).then(|| {
        error(
            parsed,
            node,
            format!("assigns unvalidated '{source}()' directly to typed '{target}'; {ZOD_FIX}"),
        )
    })
}
