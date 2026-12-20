mod macros;
mod messages;

use std::sync::LazyLock;

use aho_corasick::AhoCorasick;
use tree_sitter::Node;

use self::macros::macro_message;
use self::messages::{
    EXPECT, EXPECT_ERR, FORGET, INVALID_MEMORY, LEAK, PROCESS_EXIT, STATIC_MUT, TRANSMUTE, UNCHECKED, UNSAFE_ALLOW,
    UNSAFE_BLOCK, UNSAFE_FUNCTION, UNSAFE_ITEM, UNWRAP, UNWRAP_ERR,
};
use super::locks::{LOCK_AWAIT, lock_across_await};
use crate::syntax::ParsedFile;

pub(super) use self::messages::SUMMARY;

const EXIT_CALLS: &[&str] = &[
    "std::process::exit",
    "process::exit",
    "std::process::abort",
    "process::abort",
];
static CALL_PREFILTER: LazyLock<Option<AhoCorasick>> = LazyLock::new(|| {
    AhoCorasick::new([
        "unwrap",
        "expect",
        "_unchecked",
        "transmute",
        "forget",
        "zeroed",
        "uninitialized",
        "leak",
        "exit",
        "abort",
    ])
    .ok()
});
static MACRO_PREFILTER: LazyLock<Option<AhoCorasick>> =
    LazyLock::new(|| AhoCorasick::new(["panic", "unreachable", "dbg", "unwrap", "expect"]).ok());

pub(super) struct ActiveMask {
    has_unsafe: bool,
    has_unsafe_code: bool,
    has_calls: bool,
    has_macros: bool,
    has_static_mut: bool,
    has_await: bool,
}

impl ActiveMask {
    pub(super) fn for_file(parsed: &ParsedFile) -> Self {
        let bytes = parsed.bytes();
        let has_unsafe = parsed.text.contains("unsafe");
        Self {
            has_unsafe,
            has_unsafe_code: has_unsafe && parsed.text.contains("unsafe_code"),
            has_calls: CALL_PREFILTER.as_ref().is_some_and(|ac| ac.is_match(bytes)),
            has_macros: MACRO_PREFILTER.as_ref().is_some_and(|ac| ac.is_match(bytes)),
            has_static_mut: parsed.text.contains("static") && parsed.text.contains("mut"),
            has_await: parsed.text.contains('.') && parsed.text.contains("await"),
        }
    }

    pub(super) fn is_empty(&self) -> bool {
        !(self.has_unsafe || self.has_calls || self.has_macros || self.has_static_mut || self.has_await)
    }

    pub(super) fn accepts(&self, kind: &str) -> bool {
        match kind {
            "unsafe_block" | "function_modifiers" | "impl_item" | "trait_item" => self.has_unsafe,
            "attribute_item" | "inner_attribute_item" => self.has_unsafe_code,
            "call_expression" => self.has_calls,
            "macro_invocation" => self.has_macros,
            "static_item" => self.has_static_mut,
            "let_declaration" => self.has_await,
            _ => false,
        }
    }
}

pub(super) fn message(parsed: &ParsedFile, node: Node<'_>, is_binary: bool) -> Option<&'static str> {
    match node.kind() {
        "unsafe_block" => Some(UNSAFE_BLOCK),
        "function_modifiers" => modifiers_unsafe(parsed, node).then_some(UNSAFE_FUNCTION),
        "impl_item" | "trait_item" => has_child_kind(node, "unsafe").then_some(UNSAFE_ITEM),
        "attribute_item" | "inner_attribute_item" => allows_unsafe(parsed, node).then_some(UNSAFE_ALLOW),
        "macro_invocation" => macro_message(parsed, node),
        "static_item" => has_child_kind(node, "mutable_specifier").then_some(STATIC_MUT),
        "let_declaration" => lock_across_await(parsed, node).then_some(LOCK_AWAIT),
        "call_expression" => call_message(parsed, node, is_binary),
        _ => None,
    }
}

fn call_message(parsed: &ParsedFile, node: Node<'_>, is_binary: bool) -> Option<&'static str> {
    let function = node.child_by_field_name("function")?;
    if function.kind() == "field_expression" {
        let field = parsed.node_text(function.child_by_field_name("field")?);
        if let Some(panic_msg) = panic_method_message(node, field) {
            return Some(panic_msg);
        }
        return field_memory_message(field);
    }
    let name = unwrapped_callee_name(parsed, function)?;
    memory_message(name).or_else(|| (!is_binary && EXIT_CALLS.contains(&name)).then_some(PROCESS_EXIT))
}

fn panic_method_message(call: Node<'_>, field: &str) -> Option<&'static str> {
    let (arity, msg) = match field {
        "unwrap" => (0, UNWRAP),
        "expect" => (1, EXPECT),
        "unwrap_err" => (0, UNWRAP_ERR),
        "expect_err" => (1, EXPECT_ERR),
        _ => return None,
    };
    call.child_by_field_name("arguments")
        .is_some_and(|arguments| argument_count(arguments) == arity)
        .then_some(msg)
}

fn field_memory_message(field: &str) -> Option<&'static str> {
    if field.ends_with("_unchecked") {
        return Some(UNCHECKED);
    }
    (field == "transmute").then_some(TRANSMUTE)
}

fn modifiers_unsafe(parsed: &ParsedFile, node: Node<'_>) -> bool {
    parsed.node_text(node).split_whitespace().any(|token| token == "unsafe")
}

fn allows_unsafe(parsed: &ParsedFile, node: Node<'_>) -> bool {
    let text = parsed.node_text(node);
    if !text.contains("unsafe_code") || !text.contains("allow") {
        return false;
    }
    text.chars()
        .filter(|character| !character.is_whitespace())
        .collect::<String>()
        .contains("allow(unsafe_code")
}

fn argument_count(arguments: Node<'_>) -> usize {
    if arguments.named_child_count() == 0 {
        return 0;
    }
    let mut cursor = arguments.walk();
    arguments
        .named_children(&mut cursor)
        .filter(|child| !matches!(child.kind(), "line_comment" | "block_comment"))
        .count()
}

fn memory_message(name: &str) -> Option<&'static str> {
    if name.ends_with("_unchecked") {
        return Some(UNCHECKED);
    }
    if name == "transmute" || name.ends_with("::transmute") {
        return Some(TRANSMUTE);
    }
    if name.ends_with("::forget") {
        return Some(FORGET);
    }
    if name.ends_with("::zeroed") || name.ends_with("::uninitialized") {
        return Some(INVALID_MEMORY);
    }
    (name == "Box::leak" || name == "std::boxed::Box::leak").then_some(LEAK)
}

fn unwrapped_callee_name<'a>(parsed: &'a ParsedFile, mut function: Node<'_>) -> Option<&'a str> {
    while function.kind() == "generic_function" {
        function = function.child_by_field_name("function")?;
    }
    match function.kind() {
        "field_expression" => Some(parsed.node_text(function.child_by_field_name("field")?)),
        _ => Some(parsed.node_text(function)),
    }
}

pub(super) fn is_binary_path(parsed: &ParsedFile) -> bool {
    let path = parsed.pure_path();
    path.file_name().is_some_and(|name| name == "main.rs")
        || path
            .components()
            .any(|component| component.as_os_str().to_str() == Some("bin"))
}

fn has_child_kind(node: Node<'_>, kind: &str) -> bool {
    let mut cursor = node.walk();
    node.children(&mut cursor).any(|child| child.kind() == kind)
}
