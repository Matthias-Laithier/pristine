use rustc_hash::FxHashMap;
use tree_sitter::Node;

use super::ast::{argument, combined_prefix, compact, http_method, normalize, path_argument, string_value};
use super::router::{branch_path, router_key};
use crate::reports::outcomes::BackendRoute;
use crate::syntax::{ParsedFile, line_of, named_subtree};

pub(super) struct AttributeRoute {
    pub(super) method: String,
    pub(super) raw_path: String,
    pub(super) line: usize,
}

pub(super) type ScopedAttrKey = (usize, String);
pub(super) type ScopedAttrEntry = (usize, Vec<AttributeRoute>);
pub(super) type ScopedAttrMap = FxHashMap<ScopedAttrKey, Option<ScopedAttrEntry>>;

pub(super) fn enclosing_mod_id(node: Node<'_>) -> usize {
    std::iter::successors(node.parent(), |current| current.parent())
        .find(|current| current.kind() == "mod_item")
        .map_or(0, |module| module.start_byte())
}

fn attached_fn<'a>(parsed: &'a ParsedFile, attr: Node<'a>) -> Option<(usize, &'a str)> {
    let target = std::iter::successors(attr.next_sibling(), |next| next.next_sibling())
        .find(|next| !matches!(next.kind(), "attribute_item" | "line_comment" | "block_comment"))?;
    if target.kind() != "function_item" {
        return None;
    }
    let name = parsed.text_of(target.child_by_field_name("name"))?;
    Some((target.start_byte(), name))
}

pub(super) fn record_attribute_route(
    map: &mut ScopedAttrMap,
    scope: usize,
    fn_start: usize,
    fn_name: String,
    route: AttributeRoute,
) {
    match map.entry((scope, fn_name)) {
        std::collections::hash_map::Entry::Vacant(slot) => {
            slot.insert(Some((fn_start, vec![route])));
        }
        std::collections::hash_map::Entry::Occupied(mut slot) => match slot.get_mut() {
            Some((existing_start, routes)) if *existing_start == fn_start => routes.push(route),
            entry => *entry = None,
        },
    }
}

fn attr_target_in_test_scope(
    parsed: &ParsedFile,
    semantics: &crate::syntax::rust_semantics::RustFileSemantics,
    node: Node<'_>,
) -> bool {
    let target = std::iter::successors(node.next_sibling(), |next| next.next_sibling())
        .find(|next| !matches!(next.kind(), "attribute_item" | "line_comment" | "block_comment"))
        .unwrap_or(node);
    semantics.in_test_scope(parsed, target)
}

pub(super) fn record_attr_node(
    parsed: &ParsedFile,
    semantics: &crate::syntax::rust_semantics::RustFileSemantics,
    node: Node<'_>,
    attr_routes: &mut ScopedAttrMap,
    facts: &mut crate::reports::outcomes::RustBackendFacts,
) {
    if attr_target_in_test_scope(parsed, semantics, node) {
        return;
    }
    let Some((fn_info, route)) = attribute_route(parsed, node) else {
        return;
    };
    facts.routes.push(BackendRoute {
        path: normalize(&[&route.raw_path]),
        method: Some(route.method.clone()),
        line: route.line,
        router_key: None,
        branch_path: Vec::new(),
    });
    if let Some((fn_start, name)) = fn_info {
        record_attribute_route(attr_routes, enclosing_mod_id(node), fn_start, name, route);
    }
}

pub(super) fn attribute_route(
    parsed: &ParsedFile,
    node: Node<'_>,
) -> Option<(Option<(usize, String)>, AttributeRoute)> {
    let mut cursor = node.walk();
    let attribute = node
        .named_children(&mut cursor)
        .find(|child| child.kind() == "attribute")?;
    let name = (attribute.named_child_count() > 0)
        .then(|| attribute.named_child(0))
        .flatten()?;
    let method = http_method(&compact(parsed, name))?;
    let arguments = attribute.child_by_field_name("arguments")?;
    let raw = named_subtree(arguments)
        .into_iter()
        .find_map(|child| string_value(parsed, child))?;
    if !raw.starts_with('/') {
        return None;
    }
    let fn_info = attached_fn(parsed, node).map(|(start, name)| (start, name.to_string()));
    Some((
        fn_info,
        AttributeRoute {
            method,
            raw_path: raw,
            line: line_of(node),
        },
    ))
}

fn rocket_route_idents(parsed: &ParsedFile, node: Node<'_>) -> Vec<String> {
    if node.kind() != "macro_invocation" {
        return Vec::new();
    }
    let Some(macro_name) = node.child_by_field_name("macro") else {
        return Vec::new();
    };
    let name = compact(parsed, macro_name);
    if name != "routes" && !name.ends_with("::routes") {
        return Vec::new();
    }
    let mut cursor = node.walk();
    let Some(tokens) = node
        .named_children(&mut cursor)
        .find(|child| child.kind() == "token_tree")
    else {
        return Vec::new();
    };
    let mut token_cursor = tokens.walk();
    tokens
        .named_children(&mut token_cursor)
        .filter(|child| child.kind() == "identifier")
        .map(|child| parsed.node_text(child).to_string())
        .collect()
}

fn mount_targets(parsed: &ParsedFile, call: Node<'_>, name: &str) -> Option<(String, Vec<String>)> {
    if name == "service" {
        let arg = argument(call, 0).filter(|node| node.kind() == "identifier")?;
        return Some((combined_prefix(parsed, call)?, vec![parsed.node_text(arg).to_string()]));
    }
    if name == "mount" {
        let prefix = path_argument(parsed, call)?;
        let idents = rocket_route_idents(parsed, argument(call, 1)?);
        return (!idents.is_empty()).then_some((prefix, idents));
    }
    None
}

pub(super) fn mounted_attribute_routes(
    parsed: &ParsedFile,
    call: Node<'_>,
    name: &str,
    attr_routes: &ScopedAttrMap,
) -> Vec<BackendRoute> {
    if attr_routes.is_empty() {
        return Vec::new();
    }
    let Some((prefix, idents)) = mount_targets(parsed, call, name) else {
        return Vec::new();
    };
    let scope = enclosing_mod_id(call);
    let key = router_key(parsed, call);
    let branches = branch_path(call);
    let call_line = line_of(call.child_by_field_name("arguments").unwrap_or(call));
    idents
        .iter()
        .filter_map(|ident| attr_routes.get(&(scope, ident.clone())).and_then(Option::as_ref))
        .flat_map(|(_, routes)| routes.iter())
        .map(|route| BackendRoute {
            path: normalize(&[&prefix, &route.raw_path]),
            method: Some(route.method.clone()),
            line: if name == "service" { call_line } else { route.line },
            router_key: key.clone(),
            branch_path: branches.clone(),
        })
        .collect()
}
