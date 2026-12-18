use tree_sitter::Node;

use super::super::{finding, scope_of};
use super::{CHECK_ID, FIX_HINT};
use crate::checks::boundaries::execution_b::rust_safety::is_in_rust_test_scope;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::parsing::function_name;
use crate::syntax::{ParsedFile, line_of, named_children};

const ATTRIBUTE_KINDS: &[&str] = &["attributes", "attribute_item", "inner_attribute_item"];
const RUST_SCOPES: &[&str] = &["function_item", "closure_expression"];
const INTERIOR_TYPES: &[&str] = &["Mutex<", "RwLock<", "RefCell<", "Cell<"];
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

fn compact(text: &str) -> String {
    text.chars().filter(|character| !character.is_whitespace()).collect()
}

fn is_test_attribute(text: &str) -> bool {
    let compact = compact(text);
    let Some(inner) = compact.strip_prefix("#![").or_else(|| compact.strip_prefix("#[")) else {
        return false;
    };
    let Some(inner) = inner.strip_suffix(']') else {
        return false;
    };
    let Some(cfg) = inner.strip_prefix("cfg(").and_then(|rest| rest.strip_suffix(')')) else {
        return inner == "test" || inner.starts_with("test(");
    };
    cfg == "test"
        || cfg == "all(test)"
        || cfg.starts_with("all(test,")
        || cfg == "any(test)"
        || cfg.starts_with("any(test,")
}

fn attribute_nodes<'a>(node: Node<'a>) -> Vec<Node<'a>> {
    if node.kind() == "attributes" {
        named_children(node)
    } else {
        vec![node]
    }
}

fn attributes<'a>(parsed: &'a ParsedFile, item: Node<'_>) -> Vec<&'a str> {
    let mut nodes: Vec<_> = named_children(item)
        .into_iter()
        .filter(|node| ATTRIBUTE_KINDS.contains(&node.kind()))
        .collect();
    let mut sibling = item.prev_sibling();
    while let Some(current) = sibling.filter(|node| ATTRIBUTE_KINDS.contains(&node.kind())) {
        nodes.push(current);
        sibling = current.prev_sibling();
    }
    nodes
        .into_iter()
        .flat_map(attribute_nodes)
        .map(|node| parsed.node_text(node))
        .collect()
}

fn test_item(parsed: &ParsedFile, item: Node<'_>) -> bool {
    let test_module = item.kind() == "mod_item"
        && parsed
            .text_of(item.child_by_field_name("name"))
            .is_some_and(|name| matches!(name, "test" | "tests"));
    test_module || attributes(parsed, item).iter().any(|text| is_test_attribute(text))
}

fn in_test_scope(parsed: &ParsedFile, node: Node<'_>) -> bool {
    if is_in_rust_test_scope(parsed, node) {
        return true;
    }
    let mut current = Some(node);
    while let Some(item) = current {
        if test_item(parsed, item) {
            return true;
        }
        current = item.parent();
    }
    false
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
    parsed
        .nodes_of(&["static_item"])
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
    let scope = scope_of(call, RUST_SCOPES)?;
    let (name, method) = mutation(parsed, call)?;
    let global = globals.iter().find(|global| !global.mutable && global.name == name)?;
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
    if parsed.is_test || !parsed.text.contains("static ") {
        return Vec::new();
    }
    let globals = globals(parsed);
    let mut findings: Vec<Finding> = globals
        .iter()
        .filter(|global| global.mutable)
        .map(|global| static_finding(parsed, global))
        .collect();
    findings.extend(
        parsed
            .nodes_of(&["call_expression"])
            .into_iter()
            .filter_map(|call| mutation_finding(parsed, call, &globals)),
    );
    findings.sort_by_key(|finding| finding.line);
    findings
}
