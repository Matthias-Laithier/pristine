use std::sync::LazyLock;

use aho_corasick::AhoCorasick;
use tree_sitter::Node;

use super::{CHECK_ID, FIX_HINT};
use crate::checks::core::values::{finding, scope_of};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::parsing::{function_name, typed_subtree_nodes};
use crate::syntax::{ParsedFile, line_of};

const RUST_SCOPES: &[&str] = &["function_item", "closure_expression"];
const INTERIOR_TYPES: &[&str] = &["Mutex<", "RwLock<", "RefCell<", "Cell<"];
const RUST_MUT_HINTS: &[&str] = &["mut", "Mutex<", "RwLock<", "RefCell<", "Cell<"];
static RUST_MUT_AC: LazyLock<Option<AhoCorasick>> = LazyLock::new(|| AhoCorasick::new(RUST_MUT_HINTS).ok());
const MUTATION_METHODS: &[&str] = &["lock", "write", "borrow_mut", "set", "replace"];
const EXEMPT_NAMES: &[&str] = &[
    "CACHE",
    "CACHES",
    "SESSION",
    "SESSIONS",
    "POOL",
    "POOLS",
    "REGISTRY",
    "REGISTRIES",
    "PARSER",
    "PARSERS",
    "LOCK",
    "LOCKS",
    "GUARD",
    "GUARDS",
    "METRIC",
    "METRICS",
    "COUNTER",
    "COUNTERS",
    "STATS",
];

struct Global<'a> {
    node: Node<'a>,
    name: &'a str,
    mutable: bool,
}

fn in_test_module(parsed: &ParsedFile, node: Node<'_>) -> bool {
    std::iter::successors(Some(node), |item| item.parent()).any(|item| {
        item.kind() == "mod_item"
            && parsed
                .text_of(item.child_by_field_name("name"))
                .is_some_and(|name| matches!(name, "test" | "tests"))
    })
}

fn in_test_scope(parsed: &ParsedFile, node: Node<'_>) -> bool {
    parsed.rust_semantics().in_test_scope(parsed, node)
        || (parsed.text.contains("mod") && parsed.text.contains("test") && in_test_module(parsed, node))
}

fn has_child(node: Node<'_>, kind: &str) -> bool {
    (0..node.child_count()).any(|index| node.child(index).is_some_and(|child| child.kind() == kind))
}

fn exempt(name: &str, kind: &str) -> bool {
    kind.contains("OnceLock") || name.split('_').any(|part| EXEMPT_NAMES.contains(&part))
}

fn global<'a>(parsed: &'a ParsedFile, node: Node<'a>) -> Option<Global<'a>> {
    if in_test_scope(parsed, node) {
        return None;
    }
    let name = parsed.node_text(node.child_by_field_name("name")?);
    let mutable = has_child(node, "mutable_specifier");
    if mutable {
        return Some(Global { node, name, mutable });
    }
    if scope_of(node, RUST_SCOPES).is_some() {
        return None;
    }
    let kind = parsed.text_of(node.child_by_field_name("type"))?;
    let interior = INTERIOR_TYPES.iter().any(|hint| kind.contains(hint));
    (interior && !exempt(name, kind)).then_some(Global {
        node,
        name,
        mutable: false,
    })
}

fn globals<'a>(parsed: &'a ParsedFile) -> Vec<Global<'a>> {
    typed_subtree_nodes(parsed.root(), &["static_item"])
        .into_iter()
        .filter_map(|node| global(parsed, node))
        .collect()
}

fn mutation<'a>(parsed: &'a ParsedFile, call: Node<'_>) -> Option<(&'a str, &'a str)> {
    let function = call
        .child_by_field_name("function")
        .filter(|node| node.kind() == "field_expression")?;
    let method = parsed.node_text(function.child_by_field_name("field")?);
    if !MUTATION_METHODS.contains(&method) {
        return None;
    }
    let receiver = function
        .child_by_field_name("value")
        .filter(|node| node.kind() == "identifier")?;
    Some((parsed.node_text(receiver), method))
}

fn static_finding(parsed: &ParsedFile, global: &Global<'_>) -> Finding {
    let message = format!("mutable static '{}' is global mutable state; {FIX_HINT}", global.name);
    finding(parsed, line_of(global.node), CHECK_ID, Severity::Error, message)
}

fn mutation_finding(parsed: &ParsedFile, call: Node<'_>, globals: &[Global<'_>]) -> Option<Finding> {
    let (name, method) = mutation(parsed, call)?;
    let global = globals.iter().find(|global| !global.mutable && global.name == name)?;
    let scope = scope_of(call, RUST_SCOPES)?;
    if in_test_scope(parsed, call) {
        return None;
    }
    let owner = function_name(&parsed.text, scope);
    let message = format!(
        "function '{owner}' calls .{method}() on module-level '{}'; {FIX_HINT}",
        global.name
    );
    Some(finding(parsed, line_of(call), CHECK_ID, Severity::Error, message))
}

pub(super) fn findings(parsed: &ParsedFile) -> Vec<Finding> {
    if parsed.is_test
        || !parsed.text.contains("static ")
        || !RUST_MUT_AC.as_ref().is_some_and(|ac| ac.is_match(parsed.bytes()))
    {
        return Vec::new();
    }
    let globals = globals(parsed);
    let mut findings: Vec<Finding> = globals
        .iter()
        .filter(|global| global.mutable)
        .map(|global| static_finding(parsed, global))
        .collect();
    if globals.iter().any(|global| !global.mutable) {
        findings.extend(
            typed_subtree_nodes(parsed.root(), &["call_expression"])
                .into_iter()
                .filter_map(|call| mutation_finding(parsed, call, &globals)),
        );
    }
    findings.sort_by_key(|finding| finding.line);
    findings
}
