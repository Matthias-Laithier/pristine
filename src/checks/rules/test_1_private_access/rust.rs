use std::num::NonZeroU16;
use std::sync::LazyLock;

use memchr::memmem;
use tree_sitter::Node;

use super::{CHECK_ID, MESSAGE, RustAccess, has_dot_underscore_loose, rust_private_name, starts_with_mock_or_fake};
use crate::checks::definitions::FileVisitor;
use crate::checks::testing::{RustTestRanges, in_tests_module, rust_test_scope_ranges};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::fields::{child_by_field_id, field_ids};
use crate::syntax::parsing::compact_text;
use crate::syntax::{Language, ParsedFile, is_in_rust_test_scope, kind_id_for, kind_name, line_of};
pub(super) const RUST_KINDS: &[&str] = &["field_expression", "call_expression", "macro_invocation"];
fn field_field_id() -> Option<NonZeroU16> {
    static ID: LazyLock<Option<NonZeroU16>> = LazyLock::new(|| Language::Rust.ts_language().field_id_for_name("field"));
    *ID
}

#[derive(Clone, Copy)]
struct RustKindIds {
    field: u16,
    call: u16,
    macro_inv: u16,
}

impl RustKindIds {
    fn new() -> Self {
        let lang = Language::Rust;
        Self {
            field: kind_id_for(lang, "field_expression"),
            call: kind_id_for(lang, "call_expression"),
            macro_inv: kind_id_for(lang, "macro_invocation"),
        }
    }
}

fn private_field(parsed: &ParsedFile, node: Node<'_>) -> bool {
    kind_name(Language::Rust, node.kind_id()) == "field_expression"
        && parsed
            .text_of(child_by_field_id(node, field_field_id()))
            .is_some_and(rust_private_name)
}

fn receiver_head(mut receiver: Node<'_>) -> Node<'_> {
    let value_field = field_ids(Language::Rust).value;
    while kind_name(Language::Rust, receiver.kind_id()) == "field_expression"
        && let Some(value) = child_by_field_id(receiver, value_field)
    {
        receiver = value;
    }
    receiver
}

fn exempt(parsed: &ParsedFile, access: Node<'_>) -> bool {
    let Some(receiver) = child_by_field_id(access, field_ids(Language::Rust).value) else {
        return true;
    };
    let head = parsed.node_text(receiver_head(receiver));
    if head == "self" || starts_with_mock_or_fake(head) {
        return true;
    }
    private_field(parsed, receiver) && !exempt(parsed, receiver)
}

fn called_function(mut function: Node<'_>) -> Option<Node<'_>> {
    let fn_field = field_ids(Language::Rust).function;
    while kind_name(Language::Rust, function.kind_id()) == "generic_function" {
        function = child_by_field_id(function, fn_field)?;
    }
    Some(function)
}

fn imports_mem(parsed: &ParsedFile, member: Option<&str>) -> bool {
    parsed.nodes_of(&["use_declaration"]).into_iter().any(|node| {
        let text = compact_text(&parsed.text, Some(node));
        text.contains("std::mem") && member.is_none_or(|member| text.contains(member))
    })
}

fn transmute_function<'a>(parsed: &'a ParsedFile, call: Node<'a>) -> Option<Node<'a>> {
    let function = called_function(child_by_field_id(call, field_ids(Language::Rust).function)?)?;
    if !parsed.node_text(function).contains("transmute") {
        return None;
    }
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

fn in_test_context(parsed: &ParsedFile, node: Node<'_>) -> bool {
    is_in_rust_test_scope(parsed, node) || in_tests_module(parsed, node)
}

struct RustPrivateVisitor {
    ids: RustKindIds,
    has_field_access: bool,
    has_transmute: bool,
    found: Vec<RustAccess>,
}

impl<'a> FileVisitor<'a> for RustPrivateVisitor {
    fn visit(&mut self, parsed: &'a ParsedFile, node: Node<'a>) {
        let id = node.kind_id();
        if self.has_field_access && id == self.ids.field {
            if private_field(parsed, node) && in_test_context(parsed, node) && !exempt(parsed, node) {
                self.found.push(node_access(parsed, node));
            }
        } else if self.has_transmute && id == self.ids.call {
            let slice = &parsed.bytes()[node.start_byte()..node.end_byte()];
            if memmem::find(slice, b"transmute").is_some()
                && in_test_context(parsed, node)
                && let Some(function) = transmute_function(parsed, node)
            {
                self.found.push(node_access(parsed, function));
            }
        } else if self.has_field_access
            && id == self.ids.macro_inv
            && has_dot_underscore_loose(parsed.node_text(node))
            && in_test_context(parsed, node)
        {
            super::rust_macros::collect_macro_accesses(parsed, node, &mut self.found);
        }
    }

    fn finish(mut self: Box<Self>, parsed: &'a ParsedFile, out: &mut Vec<Finding>) {
        self.found.sort_by_key(|access| access.0);
        out.extend(self.found.into_iter().map(|access| finding(parsed, access)));
    }
}

fn narrow_flags(parsed: &ParsedFile, scope: &RustTestRanges, field: bool, transmute: bool) -> (bool, bool) {
    let RustTestRanges::Ranges(ranges) = scope else {
        return (field, transmute);
    };
    let f = field
        && ranges
            .iter()
            .any(|&(s, e)| has_dot_underscore_loose(&parsed.text[s..e]));
    let t = transmute
        && ranges
            .iter()
            .any(|&(s, e)| memmem::find(&parsed.bytes()[s..e], b"transmute").is_some());
    (f, t)
}

pub(super) fn start_rust<'a>(parsed: &'a ParsedFile) -> Option<Box<dyn FileVisitor<'a> + 'a>> {
    let bytes = parsed.bytes();
    let has_transmute = memmem::find(bytes, b"transmute").is_some();
    let has_field_access = has_dot_underscore_loose(&parsed.text);
    if (!has_field_access && !has_transmute)
        || (!parsed.is_test && memmem::find(bytes, b"test").is_none() && memmem::find(bytes, b"quickcheck").is_none())
    {
        return None;
    }
    let scope = rust_test_scope_ranges(parsed, true);
    if scope.is_empty() {
        return None;
    }
    let (has_field_access, has_transmute) = narrow_flags(parsed, &scope, has_field_access, has_transmute);
    if !has_field_access && !has_transmute {
        return None;
    }
    Some(Box::new(RustPrivateVisitor {
        ids: RustKindIds::new(),
        has_field_access,
        has_transmute,
        found: Vec::new(),
    }))
}
