use super::utilities::finding;
use super::{Finding, MIN_PAIR, Node, ParsedFile, STATIC_STYLE_PROPS, is_static_template, line_of, named_children};

fn is_static_style_value(parsed: &ParsedFile, node: Option<Node<'_>>) -> bool {
    let Some(node) = node else {
        return false;
    };
    if node.kind() == "string" || (node.kind() == "template_string" && is_static_template(node)) {
        let text = parsed.node_text(node);
        let inner = text.get(1..text.len().saturating_sub(1)).unwrap_or("");
        return !inner.trim().to_lowercase().starts_with("var(--");
    }
    let argument = if node.kind() == "unary_expression" {
        node.child_by_field_name("argument")
    } else {
        None
    };
    let is_number = argument.is_some_and(|arg| arg.kind() == "number")
        && node
            .child_by_field_name("operator")
            .map(|operator| parsed.node_text(operator))
            .is_some_and(|operator| operator == "-" || operator == "+");
    node.kind() == "number" || is_number
}

fn style_pair_finding(parsed: &ParsedFile, pair: Node<'_>) -> Option<Finding> {
    let key = if pair.kind() == "pair" {
        pair.child_by_field_name("key")
            .map(|key| parsed.node_text(key).trim_matches(['"', '\'']))
            .unwrap_or("")
    } else {
        ""
    };
    if STATIC_STYLE_PROPS.contains(key) && is_static_style_value(parsed, pair.child_by_field_name("value")) {
        return Some(finding(
            &parsed.path,
            line_of(pair),
            format!("static inline style '{key}'; use Tailwind utilities or CSS variables"),
        ));
    }
    None
}

fn inline_style_object<'a>(parsed: &ParsedFile, attribute: Node<'a>) -> Option<Node<'a>> {
    if attribute.named_child_count() < MIN_PAIR {
        return None;
    }
    let name = attribute.named_child(0)?;
    if parsed.node_text(name) != "style" {
        return None;
    }
    let expression = attribute.named_child(1)?;
    if expression.kind() != "jsx_expression" || expression.named_child_count() == 0 {
        return None;
    }
    let object = expression.named_child(0)?;
    (object.kind() == "object").then_some(object)
}

pub(super) fn visit_style_attribute(parsed: &ParsedFile, attribute: Node<'_>, out: &mut Vec<Finding>) {
    let Some(object) = inline_style_object(parsed, attribute) else {
        return;
    };
    out.extend(
        named_children(object)
            .into_iter()
            .filter_map(|pair| style_pair_finding(parsed, pair)),
    );
}
