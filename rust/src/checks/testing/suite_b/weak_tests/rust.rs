use rustc_hash::{FxHashMap, FxHashSet};
use tree_sitter::Node;

use super::common::{PY_EMPTY_FIX, Weakness, fast_callee, finding};
use crate::checks::testing::suite_b::rust_attributes::{has_attribute, test_functions};
use crate::reports::findings::Finding;
use crate::syntax::ParsedFile;

const MACRO_ASSERT_TOKENS: &[&str] = &["assert_", "assert!", "debug_assert", "panic!", "unreachable!"];
const CALL_PREFIXES: &[&str] = &["assert_", "debug_assert_", "expect_", "verify_", "check_"];
const ASSERTION_CALLS: &[&str] = &[
    "assert",
    "debug_assert",
    "expect",
    "verify",
    "check",
    "unwrap",
    "run_ui_tests",
    "is_unpin",
    "is_send",
    "is_sync",
    "test_case",
    "test_path",
    "trybuild",
    "quickcheck",
];

#[derive(Default)]
struct Evidence<'a> {
    names: FxHashMap<&'a str, usize>,
    direct: FxHashSet<usize>,
    calls: FxHashMap<usize, Vec<usize>>,
}

fn returns_result(parsed: &ParsedFile, function: Node<'_>) -> bool {
    let base = function
        .child_by_field_name("return_type")
        .filter(|ty| ty.kind() == "generic_type")
        .and_then(|ty| ty.child_by_field_name("type"));
    parsed.text_of(base).is_some_and(|text| text.ends_with("Result"))
}

fn assertion_macro(name: &str) -> bool {
    let name = name.rsplit("::").next().unwrap_or(name);
    name.starts_with("assert_")
        || name.starts_with("debug_assert_")
        || matches!(
            name,
            "assert" | "debug_assert" | "matches" | "panic" | "unreachable" | "proptest" | "quickcheck" | "snapshot"
        )
}

fn call_name<'a>(parsed: &'a ParsedFile, call: Node<'_>) -> Option<&'a str> {
    let mut function = call.child_by_field_name("function")?;
    while function.kind() == "generic_function" {
        function = function.child_by_field_name("function")?;
    }
    match function.kind() {
        "field_expression" => parsed.text_of(function.child_by_field_name("field")),
        "scoped_identifier" => parsed.text_of(function.child_by_field_name("name")),
        "identifier" => Some(parsed.node_text(function)),
        _ => None,
    }
}

fn assertion_call(parsed: &ParsedFile, call: Node<'_>) -> bool {
    let callee = fast_callee(parsed, call);
    if callee.split("::").any(|segment| segment == "trybuild") {
        return true;
    }
    call_name(parsed, call).is_some_and(|name| {
        ASSERTION_CALLS.contains(&name) || CALL_PREFIXES.iter().any(|prefix| name.starts_with(prefix))
    })
}

fn text_contains_assertion(text: &str) -> bool {
    MACRO_ASSERT_TOKENS.iter().any(|token| text.contains(token))
}

fn asserting_macros(parsed: &ParsedFile) -> FxHashSet<&str> {
    parsed
        .nodes_of(&["macro_definition"])
        .into_iter()
        .filter(|node| text_contains_assertion(parsed.node_text(*node)))
        .filter_map(|node| parsed.text_of(node.child_by_field_name("name")))
        .collect()
}

fn compile_time_assertion(parsed: &ParsedFile, node: Node<'_>) -> bool {
    let pattern = if node.kind() == "const_item" { "name" } else { "pattern" };
    let complete = node.child_by_field_name("type").is_some() && node.child_by_field_name("value").is_some();
    parsed.text_of(node.child_by_field_name(pattern)) == Some("_") && complete
}

fn node_is_assertion(parsed: &ParsedFile, node: Node<'_>, local_macros: &FxHashSet<&str>) -> bool {
    match node.kind() {
        "macro_invocation" => {
            let macro_name = node.child_by_field_name("macro");
            let name = parsed.text_of(macro_name).unwrap_or("");
            let name = name.rsplit("::").next().unwrap_or("");
            assertion_macro(name) || local_macros.contains(name) || text_contains_assertion(parsed.node_text(node))
        }
        "call_expression" => assertion_call(parsed, node),
        "const_item" | "let_declaration" => compile_time_assertion(parsed, node),
        _ => false,
    }
}

fn enclosing_function<'tree>(node: Node<'tree>) -> Option<Node<'tree>> {
    std::iter::successors(node.parent(), |current| current.parent()).find(|current| current.kind() == "function_item")
}

fn function_names(parsed: &ParsedFile) -> FxHashMap<&str, usize> {
    parsed
        .nodes_of(&["function_item"])
        .into_iter()
        .filter_map(|function| {
            let name = parsed.text_of(function.child_by_field_name("name")).unwrap_or("");
            (!name.is_empty()).then_some((name, function.id()))
        })
        .collect()
}

fn index_evidence(parsed: &ParsedFile) -> Evidence<'_> {
    let local_macros = asserting_macros(parsed);
    let mut evidence = Evidence {
        names: function_names(parsed),
        ..Evidence::default()
    };
    for node in parsed.nodes_of(&["macro_invocation", "call_expression", "const_item", "let_declaration"]) {
        let Some(owner) = enclosing_function(node) else {
            continue;
        };
        if node_is_assertion(parsed, node, &local_macros) {
            evidence.direct.insert(owner.id());
            continue;
        }
        if node.kind() != "call_expression" {
            continue;
        }
        let helper = call_name(parsed, node)
            .and_then(|name| evidence.names.get(name))
            .copied();
        if let Some(helper) = helper {
            evidence.calls.entry(owner.id()).or_default().push(helper);
        }
    }
    evidence
}

fn has_asserting_callee(callees: &[usize], asserting: &FxHashSet<usize>) -> bool {
    callees.iter().any(|callee| asserting.contains(callee))
}

fn asserting_functions(evidence: &Evidence<'_>) -> FxHashSet<usize> {
    let mut asserting = evidence.direct.clone();
    loop {
        let newly: Vec<usize> = evidence
            .calls
            .iter()
            .filter(|(owner, _)| !asserting.contains(*owner))
            .filter(|(_, callees)| has_asserting_callee(callees, &asserting))
            .map(|(owner, _)| *owner)
            .collect();
        if newly.is_empty() {
            break;
        }
        asserting.extend(newly);
    }
    asserting
}

pub(super) fn weak_tests(parsed: &ParsedFile) -> Vec<Finding> {
    if !parsed.is_test && !parsed.text.contains("test") {
        return Vec::new();
    }
    let tests = test_functions(parsed);
    if tests.is_empty() {
        return Vec::new();
    }
    let asserting = asserting_functions(&index_evidence(parsed));
    tests
        .into_iter()
        .filter(|function| {
            !has_attribute(parsed, *function, &["should_panic"])
                && !returns_result(parsed, *function)
                && !asserting.contains(&function.id())
        })
        .map(|function| {
            let name = parsed.text_of(function.child_by_field_name("name")).unwrap_or("");
            let weakness = Weakness::Empty;
            finding(
                parsed,
                function,
                weakness.severity(),
                weakness.message(Some(name), PY_EMPTY_FIX),
            )
        })
        .collect()
}
