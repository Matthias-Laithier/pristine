use super::{EFFECTIVELY_PUBLIC, is_private, starts_with_mock_or_fake};
use crate::checks::testing::suite_a::script_scopes::{
    ScriptResolution, has_script_test_suffix, nodes_in_spans, script_tests,
};
use crate::syntax::ParsedFile;
use crate::syntax::python_scopes::ancestors;
use tree_sitter::Node;
const SPIES: &[&str] = &["vi.spyOn", "jest.spyOn", "vitest.vi.spyOn", "@jest/globals.jest.spyOn"];
fn spy_arguments_cover(parsed: &ParsedFile, resolution: &mut ScriptResolution, node: Node<'_>) -> bool {
    let call = ancestors(node)
        .into_iter()
        .find(|holder| holder.kind() == "call_expression");
    let Some((call, arguments)) =
        call.and_then(|call| call.child_by_field_name("arguments").map(|arguments| (call, arguments)))
    else {
        return false;
    };
    if arguments.named_child_count() == 0 || !SPIES.contains(&resolution.qualified(parsed, call).as_str()) {
        return false;
    }
    arguments
        .named_child(0)
        .is_some_and(|first| first.start_byte() <= node.start_byte() && node.end_byte() <= first.end_byte())
}
fn exempt(parsed: &ParsedFile, resolution: &mut ScriptResolution, node: Node<'_>) -> bool {
    let Some(receiver) = node.child_by_field_name("object") else {
        return true;
    };
    let property = parsed.text_of(node.child_by_field_name("property")).unwrap_or("");
    if EFFECTIVELY_PUBLIC.contains(&property) {
        return true;
    }
    let mut head = receiver;
    while head.kind() == "member_expression"
        && let Some(inner) = head.child_by_field_name("object")
    {
        head = inner;
    }
    let head = parsed.node_text(head);
    if head == "this" || starts_with_mock_or_fake(head) {
        return true;
    }
    let nested_private =
        is_private(parsed, receiver, "member_expression", "property") && !exempt(parsed, resolution, receiver);
    nested_private || spy_arguments_cover(parsed, resolution, node)
}
pub(super) fn accesses(parsed: &ParsedFile) -> Vec<Node<'_>> {
    if !has_script_test_suffix(parsed.pure_path()) {
        return Vec::new();
    }
    let members: Vec<Node<'_>> = parsed
        .nodes_of(&["member_expression"])
        .into_iter()
        .filter(|node| is_private(parsed, *node, "member_expression", "property"))
        .collect();
    if members.is_empty() {
        return Vec::new();
    }
    let tests = script_tests(parsed);
    let mut resolution = tests.resolution;
    nodes_in_spans(&members, &tests.callbacks)
        .into_iter()
        .filter(|node| !exempt(parsed, &mut resolution, *node))
        .collect()
}
