use super::{
    ALT_FIX, CHECK_ID, CLICK_FIX, FORM_BUTTON_TYPE_MSG, Finding, INSPECTED_TAGS, INTERACTIVE_TAGS, JsxAttrs,
    KEYBOARD_HANDLERS, NON_SEMANTIC_CLICK_TAGS, Node, PLACEHOLDER_HREFS, PRESENTATIONAL_ROLES, ParsedFile, Severity,
    check_finding, has_spread_props, jsx_attributes, non_comment_children, tag_name,
};
fn string_attribute_value<'a>(parsed: &'a ParsedFile, value: Option<Node<'_>>) -> Option<&'a str> {
    let value = value?;
    match value.kind() {
        "string" => Some(parsed.node_text(value).trim_matches(['"', '\''])),
        "jsx_expression" => {
            let parts = non_comment_children(value);
            if parts.len() == 1 && matches!(parts[0].kind(), "string" | "template_string") {
                Some(parsed.node_text(parts[0]).trim_matches(['"', '\'', '`']))
            } else {
                None
            }
        }
        _ => None,
    }
}

pub(super) fn is_nullish_attr(parsed: &ParsedFile, value: Option<Node<'_>>) -> bool {
    let Some(value) = value else {
        return false;
    };
    if value.kind() != "jsx_expression" {
        return false;
    }
    let parts = non_comment_children(value);
    if parts.len() != 1 {
        return false;
    }
    let mut inner = parts[0];
    while inner.kind() == "parenthesized_expression" {
        let inner_parts = non_comment_children(inner);
        if inner_parts.is_empty() {
            break;
        }
        inner = inner_parts[0];
    }
    matches!(inner.kind(), "null" | "undefined") || matches!(parsed.node_text(inner), "null" | "undefined")
}

fn handler_expression(inner: Node<'_>) -> Option<Node<'_>> {
    let body = inner.child_by_field_name("body")?;
    if body.kind() != "statement_block" {
        return Some(body);
    }
    let statements = non_comment_children(body);
    if statements.len() != 1 || statements[0].kind() != "expression_statement" {
        return None;
    }
    non_comment_children(statements[0]).first().copied()
}

fn is_stop_propagation_only(parsed: &ParsedFile, handler: Option<Node<'_>>) -> bool {
    let Some(handler) = handler else {
        return false;
    };
    if handler.kind() != "jsx_expression" {
        return false;
    }
    let parts = non_comment_children(handler);
    if parts.len() != 1 || !matches!(parts[0].kind(), "arrow_function" | "function_expression") {
        return false;
    }
    let Some(expr) = handler_expression(parts[0]) else {
        return false;
    };
    expr.kind() == "call_expression"
        && parsed
            .text_of(expr.child_by_field_name("function"))
            .unwrap_or("")
            .ends_with(".stopPropagation")
}

pub(super) fn is_placeholder_href(parsed: &ParsedFile, value: Option<Node<'_>>) -> bool {
    let Some(text) = string_attribute_value(parsed, value) else {
        return false;
    };
    let stripped = text.trim().to_lowercase();
    PLACEHOLDER_HREFS.contains(&stripped.as_str()) || stripped.starts_with("javascript:")
}
fn is_non_semantic_clickable(parsed: &ParsedFile, tag: &str, attrs: &JsxAttrs<'_, '_>) -> bool {
    if !NON_SEMANTIC_CLICK_TAGS.contains(&tag) || !attrs.contains_key("onClick") {
        return false;
    }
    let role = attrs.get("role").copied().flatten();
    if string_attribute_value(parsed, role).is_some_and(|role| PRESENTATIONAL_ROLES.contains(&role)) {
        return false;
    }
    let missing_semantics =
        !attrs.contains_key("role") || KEYBOARD_HANDLERS.iter().all(|name| !attrs.contains_key(name));
    missing_semantics && !is_stop_propagation_only(parsed, attrs.get("onClick").copied().flatten())
}

pub(super) fn might_flag_element(parsed: &ParsedFile, tag: &str, element: Node<'_>) -> bool {
    if !INSPECTED_TAGS.contains(&tag) {
        return false;
    }
    let element_text = parsed.node_text(element);
    if NON_SEMANTIC_CLICK_TAGS.contains(&tag) && !element_text.contains("onClick") {
        return false;
    }
    if tag == "a" && !element_text.contains("href") && !element_text.contains("onClick") {
        return false;
    }
    !has_spread_props(element)
}

fn matching_ancestor_tag<'a>(parsed: &'a ParsedFile, current: Node<'_>, target_tags: &[&str]) -> Option<&'a str> {
    if current.kind() != "jsx_element" {
        return None;
    }
    let opening = current.child_by_field_name("open_tag")?;
    let tag = tag_name(parsed, opening);
    target_tags.contains(&tag).then_some(tag)
}

fn ancestor_tag<'a>(parsed: &'a ParsedFile, element: Node<'_>, target_tags: &[&str]) -> Option<&'a str> {
    let mut holder = element.parent();
    if let Some(parent) = holder
        && parent.kind() == "jsx_element"
    {
        holder = parent.parent();
    }
    while let Some(current) = holder {
        if let Some(tag) = matching_ancestor_tag(parsed, current, target_tags) {
            return Some(tag);
        }
        holder = current.parent();
    }
    None
}

pub(super) fn structural_element_finding(parsed: &ParsedFile, tag: &str, element: Node<'_>) -> Option<Finding> {
    if INTERACTIVE_TAGS.contains(&tag)
        && let Some(outer) = ancestor_tag(parsed, element, INTERACTIVE_TAGS)
    {
        return Some(check_finding!(
            parsed,
            element,
            Severity::Error,
            format!(
                "nested interactive '<{tag}>' inside '<{outer}>' breaks accessibility and causes HTML/hydration errors"
            )
        ));
    }
    if tag == "button" && !has_spread_props(element) {
        let attrs = jsx_attributes(parsed, element);
        if !attrs.contains_key("type") && ancestor_tag(parsed, element, &["form"]).is_some() {
            return Some(check_finding!(parsed, element, Severity::Warning, FORM_BUTTON_TYPE_MSG));
        }
    }
    None
}

pub(super) fn clickable_finding(
    parsed: &ParsedFile,
    tag: &str,
    element: Node<'_>,
    attrs: &JsxAttrs<'_, '_>,
) -> Option<Finding> {
    is_non_semantic_clickable(parsed, tag, attrs).then(|| {
        check_finding!(
            parsed,
            element,
            Severity::Error,
            format!("clickable '<{tag}>' lacks role and keyboard handler; {CLICK_FIX}")
        )
    })
}

pub(super) fn image_finding(
    parsed: &ParsedFile,
    tag: &str,
    element: Node<'_>,
    attrs: &JsxAttrs<'_, '_>,
) -> Option<Finding> {
    (tag == "img" && !attrs.contains_key("alt")).then(|| {
        check_finding!(
            parsed,
            element,
            Severity::Error,
            format!("'<img>' is missing an 'alt' attribute; {ALT_FIX}")
        )
    })
}
