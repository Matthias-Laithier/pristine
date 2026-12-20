use tree_sitter::Node;

use crate::checks::testing::in_drop_impl;
use crate::syntax::ParsedFile;
use crate::syntax::parsing::subtree_nodes;
use crate::syntax::rust_test_scope::is_rust_test_fn_attribute;

const ZERO_DURATION_FORMS: &[&str] = &[
    "ZERO",
    "from_secs(0)",
    "from_millis(0)",
    "from_micros(0)",
    "from_nanos(0)",
    "from_secs_f64(0.0)",
    "from_secs_f64(0.)",
    "from_secs_f32(0.0)",
    "from_secs_f32(0.)",
    "new(0,0)",
];
const DEADLINE_MARKERS: &[&str] = &["deadline", "timeout", "elapsed", "Instant::now"];
const WHILE_BOUND_MARKERS: &[&str] = &[
    "deadline",
    "timeout",
    "elapsed",
    "Instant::now",
    "attempts",
    "retries",
    "remaining",
];
const LOOP_EXITS: &[&str] = &["break", "return", "panic!"];
const MULTI_TEST_ATTRIBUTES: &[&str] = &["rstest", "test_case", "test_matrix", "proptest", "quickcheck"];

pub(super) fn enclosing_function<'tree>(node: Node<'tree>) -> Option<Node<'tree>> {
    std::iter::successors(node.parent(), |current| current.parent()).find(|current| current.kind() == "function_item")
}

pub(super) fn is_zero_duration_sleep(parsed: &ParsedFile, call: Node<'_>) -> bool {
    let Some(arg) = call
        .child_by_field_name("arguments")
        .and_then(|args| args.named_child(0))
    else {
        return false;
    };
    let compact: String = parsed
        .node_text(arg)
        .chars()
        .filter(|character| !character.is_whitespace())
        .collect();
    compact
        .rsplit_once("Duration::")
        .is_some_and(|(_, rest)| ZERO_DURATION_FORMS.contains(&rest))
}

fn is_bounded_range(mut expr: Node<'_>) -> bool {
    while expr.kind() == "parenthesized_expression" && expr.named_child_count() == 1 {
        let Some(inner) = expr.named_child(0) else {
            return false;
        };
        expr = inner;
    }
    expr.kind() == "range_expression" && expr.named_child_count() == 2
}

fn has_while_bound(parsed: &ParsedFile, cond: Node<'_>) -> bool {
    let text = parsed.node_text(cond);
    WHILE_BOUND_MARKERS.iter().any(|marker| text.contains(marker))
}

fn has_deadline_exit(parsed: &ParsedFile, body: Node<'_>) -> bool {
    let text = parsed.node_text(body);
    DEADLINE_MARKERS.iter().any(|m| text.contains(m)) && LOOP_EXITS.iter().any(|exit| text.contains(exit))
}

fn is_bounded_loop(parsed: &ParsedFile, node: Node<'_>) -> bool {
    match node.kind() {
        "for_expression" => node.child_by_field_name("value").is_some_and(is_bounded_range),
        "while_expression" => node
            .child_by_field_name("condition")
            .is_some_and(|cond| has_while_bound(parsed, cond)),
        "loop_expression" => node
            .child_by_field_name("body")
            .is_some_and(|body| has_deadline_exit(parsed, body)),
        _ => false,
    }
}

pub(super) fn is_bounded_polling_sleep(parsed: &ParsedFile, call: Node<'_>) -> bool {
    let mut current = call.parent();
    while let Some(node) = current {
        if node.kind() == "function_item" {
            return false;
        }
        if is_bounded_loop(parsed, node) {
            return true;
        }
        current = node.parent();
    }
    false
}

fn function_attributes(function: Node<'_>) -> impl Iterator<Item = Node<'_>> {
    std::iter::successors(function.prev_named_sibling(), |node| node.prev_named_sibling())
        .take_while(|node| {
            matches!(
                node.kind(),
                "attribute_item" | "line_comment" | "block_comment" | "doc_comment"
            )
        })
        .filter(|node| node.kind() == "attribute_item")
}

fn attribute_short_name<'a>(parsed: &'a ParsedFile, attribute: Node<'_>) -> &'a str {
    let name = parsed
        .text_of(attribute.named_child(0).and_then(|inner| inner.named_child(0)))
        .unwrap_or("");
    name.rsplit("::").next().unwrap_or(name)
}

fn has_serial_attribute(parsed: &ParsedFile, function: Node<'_>) -> bool {
    function_attributes(function)
        .any(|attribute| matches!(attribute_short_name(parsed, attribute), "serial" | "file_serial"))
}

fn is_zero_arg_lock_call(parsed: &ParsedFile, node: Node<'_>) -> bool {
    if node.kind() != "call_expression" {
        return false;
    }
    let Some(func) = node
        .child_by_field_name("function")
        .filter(|func| func.kind() == "field_expression")
    else {
        return false;
    };
    let is_guard = matches!(
        parsed.text_of(func.child_by_field_name("field")),
        Some("lock" | "write")
    );
    let zero_args = node
        .child_by_field_name("arguments")
        .is_some_and(|args| args.named_child_count() == 0);
    is_guard && zero_args
}

fn has_prior_lock_guard(parsed: &ParsedFile, function: Node<'_>, call: Node<'_>) -> bool {
    let Some(body) = function.child_by_field_name("body") else {
        return false;
    };
    subtree_nodes(body)
        .into_iter()
        .any(|node| node.end_byte() <= call.start_byte() && is_zero_arg_lock_call(parsed, node))
}

pub(super) fn is_serialized_rust_call(parsed: &ParsedFile, call: Node<'_>) -> bool {
    in_drop_impl(parsed, call)
        || enclosing_function(call).is_some_and(|function| {
            has_serial_attribute(parsed, function) || has_prior_lock_guard(parsed, function, call)
        })
}

fn is_sync_single_test_fn(parsed: &ParsedFile, function: Node<'_>) -> bool {
    let is_async = function
        .children(&mut function.walk())
        .any(|child| child.kind() == "function_modifiers" && parsed.node_text(child).contains("async"));
    let expands_multiple = function_attributes(function)
        .any(|attribute| MULTI_TEST_ATTRIBUTES.contains(&attribute_short_name(parsed, attribute)));
    !is_async && !expands_multiple
}

pub(super) fn is_single_sync_integration_test(parsed: &ParsedFile) -> bool {
    let path = parsed.pure_path();
    let under_src = path
        .components()
        .any(|component| component.as_os_str().eq_ignore_ascii_case("src"));
    let in_tests_root = path
        .parent()
        .and_then(|parent| parent.file_name())
        .and_then(|name| name.to_str())
        == Some("tests");
    if under_src || !in_tests_root {
        return false;
    }
    let has_test_macro = parsed.nodes_of(&["macro_invocation"]).into_iter().any(|node| {
        let name = parsed.text_of(node.child_by_field_name("macro")).unwrap_or("");
        matches!(name.rsplit("::").next().unwrap_or(name), "proptest" | "quickcheck")
    });
    if has_test_macro {
        return false;
    }
    let test_fns: Vec<Node<'_>> = parsed
        .nodes_of(&["function_item"])
        .into_iter()
        .filter(|function| function_attributes(*function).any(|attr| is_rust_test_fn_attribute(parsed.node_text(attr))))
        .collect();
    test_fns.len() == 1 && is_sync_single_test_fn(parsed, test_fns[0])
}
