use super::super::in_rust_test_context;
use super::{CHECK_ID, MESSAGE, RustAccess, rust_private_name, starts_with_mock_or_fake};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::parsing::compact_text;
use crate::syntax::{ParsedFile, line_of};
use tree_sitter::Node;

fn private_field(parsed: &ParsedFile, node: Node<'_>) -> bool {
    node.kind() == "field_expression"
        && parsed
            .text_of(node.child_by_field_name("field"))
            .is_some_and(rust_private_name)
}

fn receiver_head(mut receiver: Node<'_>) -> Node<'_> {
    while receiver.kind() == "field_expression"
        && let Some(value) = receiver.child_by_field_name("value")
    {
        receiver = value;
    }
    receiver
}

fn exempt(parsed: &ParsedFile, access: Node<'_>) -> bool {
    let Some(receiver) = access.child_by_field_name("value") else {
        return true;
    };
    let head = parsed.node_text(receiver_head(receiver));
    if head == "self" || starts_with_mock_or_fake(head) {
        return true;
    }
    private_field(parsed, receiver) && !exempt(parsed, receiver)
}

fn called_function(mut function: Node<'_>) -> Option<Node<'_>> {
    while function.kind() == "generic_function" {
        function = function.child_by_field_name("function")?;
    }
    Some(function)
}

fn imports_mem(parsed: &ParsedFile, member: Option<&str>) -> bool {
    parsed.nodes_of(&["use_declaration"]).into_iter().any(|node| {
        let text = compact_text(&parsed.text, Some(node));
        text.contains("std::mem") && member.is_none_or(|member| text.contains(member))
    })
}

fn transmute_function<'a>(parsed: &ParsedFile, call: Node<'a>) -> Option<Node<'a>> {
    let function = called_function(call.child_by_field_name("function")?)?;
    let name = compact_text(&parsed.text, Some(function));
    let name = name.trim_start_matches("::");
    if name == "std::mem::transmute" {
        return Some(function);
    }
    let imported = if name == "mem::transmute" {
        imports_mem(parsed, None)
    } else {
        name == "transmute" && imports_mem(parsed, Some("transmute"))
    };
    imported.then_some(function)
}

fn candidates<'a>(parsed: &'a ParsedFile, kind: &str) -> Vec<Node<'a>> {
    parsed
        .nodes_of(&[kind])
        .into_iter()
        .filter(|node| in_rust_test_context(parsed, *node))
        .collect()
}

fn node_access(parsed: &ParsedFile, node: Node<'_>) -> RustAccess {
    (node.start_byte(), line_of(node), parsed.node_text(node).to_string())
}

fn finding(parsed: &ParsedFile, access: RustAccess) -> Finding {
    Finding::code(
        parsed.path.clone(),
        access.1,
        CHECK_ID,
        Severity::Warning,
        MESSAGE.replace("{}", &access.2),
    )
}

pub(super) fn findings(parsed: &ParsedFile) -> Vec<Finding> {
    if (!parsed.is_test && !parsed.text.contains("test"))
        || (!parsed.text.contains('_') && !parsed.text.contains("transmute"))
    {
        return Vec::new();
    }
    let mut found: Vec<RustAccess> = candidates(parsed, "field_expression")
        .into_iter()
        .filter(|node| private_field(parsed, *node) && !exempt(parsed, *node))
        .map(|node| node_access(parsed, node))
        .collect();
    found.extend(
        candidates(parsed, "call_expression")
            .into_iter()
            .filter_map(|call| transmute_function(parsed, call))
            .map(|node| node_access(parsed, node)),
    );
    found.extend(super::rust_macros::accesses(parsed));
    found.sort_by_key(|access| access.0);
    found.into_iter().map(|access| finding(parsed, access)).collect()
}
