use rustc_hash::FxHashSet;
use tree_sitter::Node;

use super::extractors::has_extractor_param;
use super::{callee, compact, first_argument, function_node, has_import, method};
use crate::syntax::ParsedFile;
use crate::syntax::parsing::{is_async, subtree_nodes};

const ROUTE_ATTRS: &[&str] = &["get", "post", "put", "patch", "delete"];
const PAREN_ROUTE_ATTRS: &[&str] = &["head", "options", "route"];
const ROUTE_METHODS: &[&str] = &["get", "post", "put", "patch", "delete", "head", "options", "any"];

pub struct RouteContext<'a> {
    axum: bool,
    actix: bool,
    registered_handlers: FxHashSet<&'a str>,
    route_attr_fns: FxHashSet<usize>,
}

impl<'a> RouteContext<'a> {
    pub fn new(parsed: &'a ParsedFile) -> Self {
        let axum = has_import(parsed, &["axum"]);
        let actix = has_import(parsed, &["actix_web"]);
        let registered_handlers = if axum || actix {
            collect_registered_handlers(parsed, axum, actix)
        } else {
            FxHashSet::default()
        };
        let route_attr_fns = collect_route_attr_fns(parsed);
        Self {
            axum,
            actix,
            registered_handlers,
            route_attr_fns,
        }
    }

    pub fn is_route_function(&self, parsed: &ParsedFile, function: Node<'_>) -> bool {
        if self.route_attr_fns.contains(&function.start_byte()) {
            return true;
        }
        if function
            .child_by_field_name("name")
            .is_some_and(|name| self.registered_handlers.contains(parsed.node_text(name)))
        {
            return true;
        }
        is_async(function)
            && function
                .child_by_field_name("parameters")
                .is_some_and(|parameters| has_extractor_param(parsed, parameters, self.axum, self.actix))
    }

    pub fn is_route_closure(&self, parsed: &ParsedFile, closure: Node<'_>) -> bool {
        if !self.axum && !self.actix {
            return false;
        }
        let Some(call) = parent_call_for_arg(closure) else {
            return false;
        };
        if self.actix && method(parsed, call).as_deref() == Some("to") && is_actix_route_chain(parsed, call) {
            return true;
        }
        self.axum && is_axum_method_router_call(parsed, call) && is_in_route_registration(parsed, call)
    }
}

fn route_attribute(parsed: &ParsedFile, attribute: Node<'_>) -> bool {
    let text = compact(parsed, Some(attribute));
    let Some(inner) = text
        .strip_prefix("#[")
        .or_else(|| text.strip_prefix("#!["))
        .and_then(|text| text.strip_suffix(']'))
    else {
        return false;
    };
    let has_parens = inner.contains('(');
    let name = inner.split('(').next().unwrap_or(inner);
    name.rsplit("::")
        .next()
        .is_some_and(|leaf| ROUTE_ATTRS.contains(&leaf) || (has_parens && PAREN_ROUTE_ATTRS.contains(&leaf)))
}

fn collect_route_attr_fns(parsed: &ParsedFile) -> FxHashSet<usize> {
    let mut fns = FxHashSet::default();
    if !parsed.text.contains('#') || !parsed.text.contains('[') {
        return fns;
    }
    for attr in parsed.nodes_of(&["attribute_item", "attributes"]) {
        if route_attribute(parsed, attr)
            && let Some(target) = next_non_attr_sibling(attr)
            && target.kind() == "function_item"
        {
            fns.insert(target.start_byte());
        }
    }
    fns
}

fn next_non_attr_sibling(attr: Node<'_>) -> Option<Node<'_>> {
    std::iter::successors(attr.next_named_sibling(), |node| node.next_named_sibling()).find(|node| {
        !matches!(
            node.kind(),
            "attribute_item" | "attributes" | "line_comment" | "block_comment" | "doc_comment"
        )
    })
}

fn parent_call_for_arg<'tree>(node: Node<'tree>) -> Option<Node<'tree>> {
    let args = node.parent().filter(|parent| parent.kind() == "arguments")?;
    args.parent()
        .filter(|parent| parent.kind() == "call_expression" && parent.child_by_field_name("arguments") == Some(args))
}

fn is_axum_method_router_call(parsed: &ParsedFile, call: Node<'_>) -> bool {
    if let Some(name) = method(parsed, call) {
        return ROUTE_METHODS.contains(&name.as_str());
    }
    let raw = callee(parsed, call);
    raw.rsplit("::")
        .next()
        .is_some_and(|leaf| ROUTE_METHODS.contains(&leaf))
}

fn is_in_route_registration(parsed: &ParsedFile, call: Node<'_>) -> bool {
    std::iter::successors(call.parent(), |current| current.parent())
        .any(|node| node.kind() == "call_expression" && method(parsed, node).as_deref() == Some("route"))
}

fn is_actix_route_chain(parsed: &ParsedFile, call: Node<'_>) -> bool {
    let Some(function) = function_node(call) else {
        return false;
    };
    let text = compact(parsed, function.child_by_field_name("value"));
    text.contains("web::") || text.contains("resource(") || text.contains("route(")
}

fn collect_registered_handlers(parsed: &ParsedFile, axum: bool, actix: bool) -> FxHashSet<&str> {
    let mut handlers = FxHashSet::default();
    for call in parsed.nodes_of(&["call_expression"]) {
        match method(parsed, call).as_deref() {
            Some("route") if axum => collect_axum_route_handlers(parsed, call, &mut handlers),
            Some("to") if actix && is_actix_route_chain(parsed, call) => add_handler_ident(parsed, call, &mut handlers),
            _ => {}
        }
    }
    handlers
}

fn second_argument(call: Node<'_>) -> Option<Node<'_>> {
    let arguments = call.child_by_field_name("arguments")?;
    let mut cursor = arguments.walk();
    arguments
        .named_children(&mut cursor)
        .filter(|node| !matches!(node.kind(), "line_comment" | "block_comment"))
        .nth(1)
}

fn collect_axum_route_handlers<'a>(parsed: &'a ParsedFile, call: Node<'_>, handlers: &mut FxHashSet<&'a str>) {
    let Some(router_arg) = second_argument(call) else {
        return;
    };
    for inner in subtree_nodes(router_arg) {
        if inner.kind() == "call_expression" && is_axum_method_router_call(parsed, inner) {
            add_handler_ident(parsed, inner, handlers);
        }
    }
}

fn add_handler_ident<'a>(parsed: &'a ParsedFile, call: Node<'_>, handlers: &mut FxHashSet<&'a str>) {
    if let Some(arg) = first_argument(call).filter(|node| node.kind() == "identifier") {
        handlers.insert(parsed.node_text(arg));
    }
}
