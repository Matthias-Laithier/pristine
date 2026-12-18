use super::check_finding;
use super::{
    CHECK_ID, Finding, JSX_OPENING_KINDS, MIN_MEGA_ROUTER_ROUTES, Names, Node, ParsedFile, ROUTER_FACTORIES, SPLIT_FIX,
    Severity, arguments, callee_text, jsx_attributes, named_children, subtree, tag_name, tail, text, trim_quotes,
};
fn references_lazy(parsed: &ParsedFile, node: Node<'_>, lazy_names: &Names<'_>) -> bool {
    !lazy_names.is_empty()
        && subtree(node)
            .into_iter()
            .any(|child| child.kind() == "identifier" && lazy_names.contains(text(parsed, Some(child))))
}

fn route_key<'a>(parsed: &'a ParsedFile, child: Node<'_>) -> &'a str {
    let key_node = child
        .child_by_field_name("key")
        .or_else(|| child.child_by_field_name("name"));
    text(parsed, Some(key_node.unwrap_or(child)))
}

fn route_children(child: Node<'_>) -> Option<Node<'_>> {
    if child.kind() != "pair" {
        return None;
    }
    child.child_by_field_name("value").filter(|node| node.kind() == "array")
}

fn route_object_info<'a>(parsed: &'a ParsedFile, object: Node<'a>, lazy_names: &Names<'a>) -> (bool, Option<Node<'a>>) {
    let mut is_lazy = references_lazy(parsed, object, lazy_names);
    let mut children_array = None;
    for child in named_children(object) {
        let key = route_key(parsed, child);
        is_lazy |= key == "lazy";
        if key == "children" {
            children_array = route_children(child).or(children_array);
        }
    }
    (is_lazy, children_array)
}

fn route_objects(current: Node<'_>) -> Vec<Node<'_>> {
    named_children(current)
        .into_iter()
        .filter(|node| node.kind() == "object")
        .collect()
}

fn count_router_array<'a>(parsed: &'a ParsedFile, array: Node<'a>, lazy_names: &Names<'a>) -> (usize, bool) {
    let mut total = 0usize;
    let mut has_lazy = false;
    let mut pending = vec![array];
    while let Some(current) = pending.pop() {
        for object in route_objects(current) {
            let (lazy, children) = route_object_info(parsed, object, lazy_names);
            total += 1;
            has_lazy |= lazy;
            pending.extend(children);
        }
    }
    (total, has_lazy)
}

pub(super) fn router_call_findings<'a>(parsed: &'a ParsedFile, lazy_names: &Names<'a>) -> Vec<Finding> {
    let mut findings = Vec::new();
    for call in parsed.nodes_of(&["call_expression"]) {
        let callee = callee_text(parsed, call);
        let call_tail = tail(&callee);
        if !ROUTER_FACTORIES.contains(&call_tail) {
            continue;
        }
        let Some(first) = arguments(call).first().copied().filter(|node| node.kind() == "array") else {
            continue;
        };
        let (count, has_lazy) = count_router_array(parsed, first, lazy_names);
        if count >= MIN_MEGA_ROUTER_ROUTES && !has_lazy {
            findings.push(check_finding!(
                parsed,
                call,
                Severity::Warning,
                format!("{call_tail} defines {count} routes with no lazy loading; {SPLIT_FIX}"),
            ));
        }
    }
    findings
}

pub(super) fn routes_jsx_findings<'a>(parsed: &'a ParsedFile, lazy_names: &Names<'a>) -> Vec<Finding> {
    let mut findings = Vec::new();
    for element in parsed.nodes_of(&["jsx_element"]) {
        let Some(open_tag) = element.child_by_field_name("open_tag") else {
            continue;
        };
        if tag_name(parsed, open_tag) != "Routes" {
            continue;
        }
        let routes: Vec<Node<'a>> = subtree(element)
            .into_iter()
            .filter(|node| JSX_OPENING_KINDS.contains(&node.kind()) && tag_name(parsed, *node) == "Route")
            .collect();
        let has_lazy = routes.iter().any(|route| {
            jsx_attributes(parsed, *route).contains_key("lazy") || references_lazy(parsed, *route, lazy_names)
        });
        if routes.len() >= MIN_MEGA_ROUTER_ROUTES && !has_lazy {
            findings.push(check_finding!(
                parsed,
                element,
                Severity::Warning,
                format!(
                    "<Routes> defines {} routes with no lazy loading; {SPLIT_FIX}",
                    routes.len()
                ),
            ));
        }
    }
    findings
}

pub(super) fn imports_router(parsed: &ParsedFile) -> bool {
    parsed.nodes_of(&["import_statement"]).into_iter().any(|statement| {
        matches!(
            trim_quotes(text(parsed, statement.child_by_field_name("source"))),
            "react-router" | "react-router-dom"
        )
    })
}
