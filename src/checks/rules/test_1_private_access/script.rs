use std::num::NonZeroU16;
use std::sync::LazyLock;

use super::{EFFECTIVELY_PUBLIC, is_private_name, starts_with_mock_or_fake};
use crate::checks::testing::suite_a::script_scopes::{
    ScriptResolution, has_script_test_suffix, nodes_in_spans, script_tests,
};
use crate::syntax::fields::{child_by_field_id, field_ids};
use crate::syntax::python_scopes::ancestors;
use crate::syntax::{Language, ParsedFile};
use tree_sitter::Node;

const SPIES: &[&str] = &["vi.spyOn", "jest.spyOn", "vitest.vi.spyOn", "@jest/globals.jest.spyOn"];

pub(super) const SCRIPT_KINDS: &[&str] = &["member_expression"];

pub(super) fn has_test_suffix(parsed: &ParsedFile) -> bool {
    has_script_test_suffix(parsed.pure_path())
}

pub(super) fn property_field_id(language: Language) -> Option<NonZeroU16> {
    static IDS: LazyLock<[Option<NonZeroU16>; 3]> = LazyLock::new(|| {
        [
            Language::TypeScript.ts_language().field_id_for_name("property"),
            Language::Tsx.ts_language().field_id_for_name("property"),
            Language::JavaScript.ts_language().field_id_for_name("property"),
        ]
    });
    match language {
        Language::TypeScript => IDS[0],
        Language::Tsx => IDS[1],
        Language::JavaScript => IDS[2],
        _ => None,
    }
}

pub(super) fn is_private_member(parsed: &ParsedFile, node: Node<'_>, property_field: Option<NonZeroU16>) -> bool {
    parsed.kind_of(node) == "member_expression"
        && child_by_field_id(node, property_field).is_some_and(|name| is_private_name(parsed.node_text(name)))
}

fn spy_arguments_cover(parsed: &ParsedFile, resolution: &mut ScriptResolution, node: Node<'_>) -> bool {
    let args_field = field_ids(parsed.language).arguments;
    let call = ancestors(node)
        .into_iter()
        .find(|holder| parsed.kind_of(*holder) == "call_expression");
    let Some((call, arguments)) =
        call.and_then(|call| child_by_field_id(call, args_field).map(|arguments| (call, arguments)))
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

fn exempt(
    parsed: &ParsedFile,
    resolution: &mut ScriptResolution,
    node: Node<'_>,
    property_field: Option<NonZeroU16>,
) -> bool {
    let obj_field = field_ids(parsed.language).object;
    let Some(receiver) = child_by_field_id(node, obj_field) else {
        return true;
    };
    let property = parsed.text_of(child_by_field_id(node, property_field)).unwrap_or("");
    if EFFECTIVELY_PUBLIC.contains(&property) {
        return true;
    }
    let mut head = receiver;
    while parsed.kind_of(head) == "member_expression"
        && let Some(inner) = child_by_field_id(head, obj_field)
    {
        head = inner;
    }
    let head = parsed.node_text(head);
    if head == "this" || starts_with_mock_or_fake(head) {
        return true;
    }
    let nested_private =
        is_private_member(parsed, receiver, property_field) && !exempt(parsed, resolution, receiver, property_field);
    nested_private || spy_arguments_cover(parsed, resolution, node)
}

pub(super) fn filter_accesses<'a>(
    parsed: &'a ParsedFile,
    members: Vec<Node<'a>>,
    property_field: Option<NonZeroU16>,
) -> Vec<Node<'a>> {
    if members.is_empty() {
        return Vec::new();
    }
    let tests = script_tests(parsed);
    let mut resolution = tests.resolution;
    nodes_in_spans(&members, &tests.callbacks)
        .into_iter()
        .filter(|node| !exempt(parsed, &mut resolution, *node, property_field))
        .collect()
}
