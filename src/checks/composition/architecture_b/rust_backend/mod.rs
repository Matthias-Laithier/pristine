mod ast;
mod bindings;
mod mounts;
mod router;
mod scan;

use tree_sitter::Node;

use crate::files::is_test_path;
use crate::imports::edges::SourceFile;
use crate::reports::outcomes::{BackendRoute, Outcome, RustBackendFacts as RustFacts};
use crate::syntax::{Language, ParsedFile, line_of};
pub(crate) use ast::norm_route;
use ast::{
    argument, call_name, combined_prefix, http_method, is_unresolved_mount_call_named, normalize, path_argument,
    receiver_call, string_value,
};
use mounts::{ScopedAttrMap, mounted_attribute_routes, record_attr_node};
pub(crate) use router::rust_route_findings;
use router::{branch_path, router_key};
use scan::{has_rust_signal, is_env_call_name, scan_candidates};

fn is_test_file(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    is_test_path(path) || name == "tests.rs" || name == "tests_support.rs" || name.ends_with("_tests.rs")
}

fn handler_methods(parsed: &ParsedFile, handler: Node<'_>) -> Vec<String> {
    let mut methods: Vec<String> =
        std::iter::successors((handler.kind() == "call_expression").then_some(handler), |node| {
            receiver_call(*node)
        })
        .filter_map(|node| http_method(&call_name(parsed, node)?))
        .collect();
    methods.reverse();
    methods
}

fn router_routes(parsed: &ParsedFile, call: Node<'_>) -> Vec<BackendRoute> {
    let (Some(raw), Some(handler), Some(prefix)) = (
        path_argument(parsed, call),
        argument(call, 1),
        combined_prefix(parsed, call),
    ) else {
        return Vec::new();
    };
    let methods = handler_methods(parsed, handler);
    if methods.is_empty() {
        return Vec::new();
    }
    let path = normalize(&[&prefix, &raw]);
    let line = line_of(call.child_by_field_name("arguments").unwrap_or(call));
    let (key, branches) = (router_key(parsed, call), branch_path(call));
    methods
        .into_iter()
        .map(|method| BackendRoute {
            path: path.clone(),
            method: Some(method),
            line,
            router_key: key.clone(),
            branch_path: branches.clone(),
        })
        .collect()
}

fn call_routes(parsed: &ParsedFile, call: Node<'_>, name: &str, attr_routes: &ScopedAttrMap) -> Vec<BackendRoute> {
    if name == "route" {
        return router_routes(parsed, call);
    }
    if name.ends_with("web::resource") {
        let (Some(raw), Some(prefix)) = (path_argument(parsed, call), combined_prefix(parsed, call)) else {
            return Vec::new();
        };
        return vec![BackendRoute {
            path: normalize(&[&prefix, &raw]),
            method: None,
            line: line_of(call),
            router_key: None,
            branch_path: Vec::new(),
        }];
    }
    mounted_attribute_routes(parsed, call, name, attr_routes)
}

fn env_fact(parsed: &ParsedFile, call: Node<'_>, name: &str) -> Option<(String, usize, String)> {
    if !is_env_call_name(name) {
        return None;
    }
    let raw = string_value(parsed, argument(call, 0)?)?;
    Some((raw.clone(), line_of(call), raw))
}

pub(crate) fn backend_for_source(path: &str, source: &SourceFile, outcome: Option<&Outcome>) -> Option<RustFacts> {
    if let Some(Outcome::Checked(checked)) = outcome
        && let Some(facts) = &checked.rust_backend
    {
        return nonempty(facts.clone());
    }
    analyze_rust(path, source.text())
}

pub(crate) fn extract_rust_backend(parsed: &ParsedFile) -> RustFacts {
    if !is_candidate(&parsed.path, &parsed.text) {
        return RustFacts::default();
    }
    collect_facts(parsed)
}

fn is_candidate(path: &str, text: &str) -> bool {
    !is_test_file(path) && has_rust_signal(text)
}

pub(crate) fn analyze_rust(path: &str, text: &str) -> Option<RustFacts> {
    if !is_candidate(path, text) {
        return None;
    }
    let parsed = ParsedFile::parse(path.to_string(), Language::Rust, text.to_string(), false).ok()?;
    nonempty(collect_facts(&parsed))
}

fn record_call_facts(parsed: &ParsedFile, node: Node<'_>, attr_routes: &ScopedAttrMap, facts: &mut RustFacts) {
    let Some(name) = call_name(parsed, node) else {
        return;
    };
    if is_unresolved_mount_call_named(parsed, node, &name) {
        facts.has_unresolved_mount = true;
    }
    facts.routes.extend(call_routes(parsed, node, &name, attr_routes));
    if let Some((key, line, raw)) = env_fact(parsed, node, &name) {
        facts.env_keys.entry(key).or_insert((line, raw));
    }
}

fn collect_facts(parsed: &ParsedFile) -> RustFacts {
    let (attrs, calls) = scan_candidates(parsed);
    if attrs.is_empty() && calls.is_empty() {
        return RustFacts::default();
    }
    let semantics = parsed.rust_semantics();
    let mut facts = RustFacts::default();
    let mut attr_routes = ScopedAttrMap::default();
    for node in attrs {
        if !semantics.in_test_scope(parsed, node) {
            record_attr_node(parsed, semantics, node, &mut attr_routes, &mut facts);
        }
    }
    for node in calls {
        if !semantics.in_test_scope(parsed, node) {
            record_call_facts(parsed, node, &attr_routes, &mut facts);
        }
    }
    facts
}

fn nonempty(facts: RustFacts) -> Option<RustFacts> {
    (!facts.routes.is_empty() || !facts.env_keys.is_empty() || facts.has_unresolved_mount).then_some(facts)
}
