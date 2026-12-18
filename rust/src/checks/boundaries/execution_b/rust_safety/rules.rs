use tree_sitter::Node;

use super::locks::{LOCK_AWAIT, lock_across_await};
use crate::syntax::ParsedFile;

const UNSAFE_BLOCK: &str = "`unsafe` block bypasses Rust's safety guarantees; wrap it in a safe, reviewed abstraction";
const UNSAFE_FUNCTION: &str =
    "`unsafe fn` widens the unsafe surface; expose a safe API and keep unsafe code in one reviewed abstraction";
const UNSAFE_ITEM: &str = "`unsafe impl`/`unsafe trait` asserts a contract the compiler cannot check; wrap it safely";
const UNSAFE_ALLOW: &str = "`#[allow(unsafe_code)]` silences the unsafe ban; remove it and use a safe abstraction";
const UNWRAP: &str =
    "`.unwrap()` panics in production; propagate with `?`, match explicitly, or use `unwrap_or`/`unwrap_or_else`";
const EXPECT: &str =
    "`.expect()` panics in production; propagate with `?`, match explicitly, or use `unwrap_or`/`unwrap_or_else`";
const PANIC: &str = "`panic!` aborts the task instead of reporting an error; return a `Result` to the caller";
const DBG: &str = "`dbg!` is a development macro that leaks values and log noise; remove it or use structured logging";
const TRANSMUTE: &str = "`transmute` reinterprets memory without validation; use a checked conversion (`TryFrom`)";
const FORGET: &str = "`mem::forget` leaks resources deterministically; let values drop normally";
const INVALID_MEMORY: &str = "`mem::zeroed`/`mem::uninitialized` create invalid values; use `Default` or `MaybeUninit`";
const LEAK: &str = "`Box::leak` leaks memory for the process lifetime; use a scoped owner or an `Arc`";
const UNCHECKED: &str = "`_unchecked` calls bypass bounds or UTF-8 validation; use the checked variant";
const STATIC_MUT: &str = "`static mut` is unsound under concurrency; use `Atomic*`, `OnceLock`, or a `Mutex`";
const PROCESS_EXIT: &str =
    "`std::process::exit`/`abort` kills the whole process from library code; return an error instead";
const EXIT_CALLS: &[&str] = &[
    "std::process::exit",
    "process::exit",
    "std::process::abort",
    "process::abort",
];

pub(super) const RULE_KINDS: &[&str] = &[
    "unsafe_block",
    "function_modifiers",
    "impl_item",
    "trait_item",
    "attribute_item",
    "inner_attribute_item",
    "call_expression",
    "macro_invocation",
    "static_item",
    "let_declaration",
];

pub(super) fn message(parsed: &ParsedFile, node: Node<'_>) -> Option<&'static str> {
    match node.kind() {
        "unsafe_block" => Some(UNSAFE_BLOCK),
        "function_modifiers" => modifiers_unsafe(parsed, node).then_some(UNSAFE_FUNCTION),
        "impl_item" | "trait_item" => has_child_kind(node, "unsafe").then_some(UNSAFE_ITEM),
        "attribute_item" | "inner_attribute_item" => allows_unsafe(parsed, node).then_some(UNSAFE_ALLOW),
        "macro_invocation" => {
            if macro_named(parsed, node, "panic") {
                Some(PANIC)
            } else {
                macro_named(parsed, node, "dbg").then_some(DBG)
            }
        }
        "static_item" => has_child_kind(node, "mutable_specifier").then_some(STATIC_MUT),
        "let_declaration" => lock_across_await(parsed, node).then_some(LOCK_AWAIT),
        "call_expression" => call_message(parsed, node),
        _ => None,
    }
}

fn call_message(parsed: &ParsedFile, node: Node<'_>) -> Option<&'static str> {
    if is_method_call(parsed, node, "unwrap", 0) {
        return Some(UNWRAP);
    }
    if is_method_call(parsed, node, "expect", 1) {
        return Some(EXPECT);
    }
    memory_message(parsed, node).or_else(|| process_exit_call(parsed, node).then_some(PROCESS_EXIT))
}

fn modifiers_unsafe(parsed: &ParsedFile, node: Node<'_>) -> bool {
    parsed.node_text(node).split_whitespace().any(|token| token == "unsafe")
}

fn allows_unsafe(parsed: &ParsedFile, node: Node<'_>) -> bool {
    parsed
        .node_text(node)
        .chars()
        .filter(|character| !character.is_whitespace())
        .collect::<String>()
        .contains("allow(unsafe_code")
}

fn is_method_call(parsed: &ParsedFile, call: Node<'_>, method: &str, arity: usize) -> bool {
    let function = call
        .child_by_field_name("function")
        .filter(|node| node.kind() == "field_expression");
    function.is_some_and(|function| {
        function
            .child_by_field_name("field")
            .is_some_and(|field| parsed.node_text(field) == method)
            && call
                .child_by_field_name("arguments")
                .is_some_and(|arguments| arguments.named_child_count() == arity)
    })
}

fn macro_named(parsed: &ParsedFile, node: Node<'_>, name: &str) -> bool {
    node.child_by_field_name("macro")
        .is_some_and(|mac| parsed.node_text(mac).rsplit("::").next() == Some(name))
}

fn memory_message(parsed: &ParsedFile, call: Node<'_>) -> Option<&'static str> {
    let name = callee_name(parsed, call)?;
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

fn callee_name<'a>(parsed: &'a ParsedFile, call: Node<'_>) -> Option<&'a str> {
    let mut function = call.child_by_field_name("function")?;
    while function.kind() == "generic_function" {
        function = function.child_by_field_name("function")?;
    }
    match function.kind() {
        "field_expression" => Some(parsed.node_text(function.child_by_field_name("field")?)),
        _ => Some(parsed.node_text(function)),
    }
}

fn process_exit_call(parsed: &ParsedFile, call: Node<'_>) -> bool {
    !is_binary_path(parsed) && callee_name(parsed, call).is_some_and(|name| EXIT_CALLS.contains(&name))
}

fn is_binary_path(parsed: &ParsedFile) -> bool {
    let path = parsed.pure_path();
    path.file_name().is_some_and(|name| name == "main.rs")
        || path
            .components()
            .any(|component| component.as_os_str().to_str() == Some("bin"))
}

fn has_child_kind(node: Node<'_>, kind: &str) -> bool {
    (0..node.child_count()).any(|index| node.child(index).is_some_and(|child| child.kind() == kind))
}
