use super::{
    DOM_EVENT_PROPS, FUNCTION_KINDS, Finding, MUTATE_ASYNC_MSG, Node, ParsedFile, Severity, enclosing_function,
    non_comment_children, outer_nodes, parent_member_call, query_finding, text,
};
use crate::syntax::parsing::is_async;
fn has_promise_catch<'a>(parsed: &ParsedFile, call: Node<'a>) -> (bool, Node<'a>) {
    let mut current = call;
    while let Some((member, next_call)) = parent_member_call(current, &["parenthesized_expression"]) {
        let property = text(parsed, member.child_by_field_name("property"));
        let caught = property == "catch"
            || (property == "then"
                && next_call
                    .child_by_field_name("arguments")
                    .is_some_and(|args| non_comment_children(args).len() >= 2));
        if caught {
            return (true, next_call);
        }
        current = next_call;
    }
    (false, current)
}

fn in_try_body(node: Node<'_>) -> bool {
    let mut current = node;
    let mut holder = node.parent();
    while let Some(parent) = holder {
        if FUNCTION_KINDS.contains(&parent.kind()) {
            return false;
        }
        if parent.kind() == "try_statement" && parent.child_by_field_name("body") == Some(current) {
            return true;
        }
        current = parent;
        holder = parent.parent();
    }
    false
}

fn unwrap_mutate_async<'a>(parsed: &ParsedFile, top: Node<'a>) -> (Node<'a>, bool, bool) {
    let mut top = top;
    let mut awaited = false;
    let mut voided = false;
    while let Some(parent) = top.parent() {
        match parent.kind() {
            "parenthesized_expression" => top = parent,
            "await_expression" => {
                awaited = true;
                top = parent;
            }
            "unary_expression" if text(parsed, parent.child_by_field_name("operator")) == "void" => {
                voided = true;
                top = parent;
            }
            _ => break,
        }
    }
    (top, awaited, voided)
}

pub(super) fn unhandled_mutate_async_finding(parsed: &ParsedFile, call: Node<'_>) -> Option<Finding> {
    if in_try_body(call) {
        return None;
    }
    let (caught, chain_top) = has_promise_catch(parsed, call);
    if caught {
        return None;
    }
    let (top, awaited, voided) = unwrap_mutate_async(parsed, chain_top);
    let holder = top.parent()?;
    let enclosing = enclosing_function(call);
    let unhandled = if enclosing.is_some_and(|function| is_dom_jsx_handler_fn(parsed, function)) {
        matches!(holder.kind(), "expression_statement" | "return_statement")
            || (awaited && matches!(holder.kind(), "variable_declarator" | "assignment_expression"))
            || enclosing.is_some_and(|function| {
                holder == function
                    && holder.kind() == "arrow_function"
                    && holder.child_by_field_name("body") == Some(top)
            })
    } else if (awaited && !voided && enclosing.is_some_and(is_async)) || holder.kind() == "return_statement" {
        return None;
    } else {
        holder.kind() == "expression_statement"
            || (awaited && matches!(holder.kind(), "variable_declarator" | "assignment_expression"))
    };
    unhandled.then(|| query_finding(parsed, call, Severity::Warning, MUTATE_ASYNC_MSG))
}
fn is_dom_jsx_handler_fn(parsed: &ParsedFile, function: Node<'_>) -> bool {
    let current = outer_nodes(function, &["parenthesized_expression"]).parent();
    let Some(current) = current else {
        return false;
    };
    if current.kind() != "jsx_expression" || current.parent().is_none_or(|parent| parent.kind() != "jsx_attribute") {
        return false;
    }
    let Some(attribute) = current.parent() else {
        return false;
    };
    let parts = non_comment_children(attribute);
    let name = parts.first().map(|node| text(parsed, Some(*node))).unwrap_or("");
    DOM_EVENT_PROPS.contains(name.strip_suffix("Capture").unwrap_or(name))
}
