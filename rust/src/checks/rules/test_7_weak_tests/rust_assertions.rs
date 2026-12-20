use std::sync::LazyLock;

use aho_corasick::AhoCorasick;
use rustc_hash::FxHashSet;
use tree_sitter::Node;

use super::common::fast_callee;
use super::rust_graph::RustAssertIds;
use crate::syntax::ParsedFile;

const ACTIVE_MACRO_TOKENS: &[&str] = &[
    "assert_",
    "assert!",
    "prop_assert_",
    "prop_assert!",
    "panic!",
    "unreachable!",
];
const DEBUG_MACRO_TOKEN: &str = "debug_assert";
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

static TEXT_ASSERT_AC: LazyLock<Option<AhoCorasick>> =
    LazyLock::new(|| AhoCorasick::new(["assert", "panic!", "unreachable!"]).ok());

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum AssertionKind {
    None,
    DebugOnly,
    Active,
}

#[derive(Default)]
pub(super) struct LocalMacros<'a> {
    active: FxHashSet<&'a str>,
    debug: FxHashSet<&'a str>,
}

impl<'a> LocalMacros<'a> {
    pub(super) fn record(&mut self, parsed: &'a ParsedFile, node: Node<'a>) {
        let Some(name) = parsed.text_of(node.child_by_field_name("name")) else {
            return;
        };
        match text_assertion_kind(parsed.node_text(node)) {
            AssertionKind::Active => {
                self.active.insert(name);
            }
            AssertionKind::DebugOnly => {
                self.debug.insert(name);
            }
            AssertionKind::None => {}
        }
    }
}

fn is_debug_assertion_name(name: &str) -> bool {
    let name = name.rsplit("::").next().unwrap_or(name);
    name == "debug_assert" || name.starts_with("debug_assert_")
}

fn is_active_assertion_macro(name: &str) -> bool {
    let name = name.rsplit("::").next().unwrap_or(name);
    name.starts_with("assert_")
        || name.starts_with("prop_assert_")
        || matches!(
            name,
            "assert" | "prop_assert" | "matches" | "panic" | "unreachable" | "proptest" | "quickcheck" | "snapshot"
        )
}

pub(super) fn call_name<'a>(parsed: &'a ParsedFile, call: Node<'_>) -> Option<&'a str> {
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

fn assertion_call_kind(parsed: &ParsedFile, call: Node<'_>, has_trybuild: bool) -> AssertionKind {
    if has_trybuild
        && fast_callee(parsed, call)
            .split("::")
            .any(|segment| segment == "trybuild")
    {
        return AssertionKind::Active;
    }
    let Some(name) = call_name(parsed, call) else {
        return AssertionKind::None;
    };
    if ASSERTION_CALLS.contains(&name) || CALL_PREFIXES.iter().any(|prefix| name.starts_with(prefix)) {
        AssertionKind::Active
    } else {
        AssertionKind::None
    }
}

fn contains_standalone_token(text: &str, token: &str) -> bool {
    let bytes = text.as_bytes();
    text.match_indices(token)
        .any(|(index, _)| index == 0 || !(bytes[index - 1].is_ascii_alphanumeric() || bytes[index - 1] == b'_'))
}

fn text_assertion_kind(text: &str) -> AssertionKind {
    if !TEXT_ASSERT_AC.as_ref().is_none_or(|ac| ac.is_match(text.as_bytes())) {
        return AssertionKind::None;
    }
    if ACTIVE_MACRO_TOKENS
        .iter()
        .any(|token| contains_standalone_token(text, token))
    {
        return AssertionKind::Active;
    }
    if contains_standalone_token(text, DEBUG_MACRO_TOKEN) {
        AssertionKind::DebugOnly
    } else {
        AssertionKind::None
    }
}

fn compile_time_assertion(parsed: &ParsedFile, node: Node<'_>, is_const: bool) -> bool {
    let pattern = if is_const { "name" } else { "pattern" };
    let complete = node.child_by_field_name("type").is_some() && node.child_by_field_name("value").is_some();
    parsed.text_of(node.child_by_field_name(pattern)) == Some("_") && complete
}

fn macro_assertion_kind(parsed: &ParsedFile, node: Node<'_>, local_macros: &LocalMacros<'_>) -> AssertionKind {
    let macro_name = node.child_by_field_name("macro");
    let name = parsed.text_of(macro_name).unwrap_or("");
    let short = name.rsplit("::").next().unwrap_or("");
    if is_debug_assertion_name(short) {
        return AssertionKind::DebugOnly;
    }
    if is_active_assertion_macro(short) || local_macros.active.contains(short) {
        return AssertionKind::Active;
    }
    let text_kind = text_assertion_kind(parsed.node_text(node));
    if text_kind != AssertionKind::None {
        return text_kind;
    }
    if local_macros.debug.contains(short) {
        AssertionKind::DebugOnly
    } else {
        AssertionKind::None
    }
}

pub(super) fn node_assertion_kind(
    parsed: &ParsedFile,
    node: Node<'_>,
    kind_id: u16,
    ids: RustAssertIds,
    local_macros: &LocalMacros<'_>,
    has_trybuild: bool,
) -> AssertionKind {
    if kind_id == ids.macro_invocation {
        macro_assertion_kind(parsed, node, local_macros)
    } else if kind_id == ids.call_expression {
        assertion_call_kind(parsed, node, has_trybuild)
    } else if (kind_id == ids.const_item || kind_id == ids.let_declaration)
        && compile_time_assertion(parsed, node, kind_id == ids.const_item)
    {
        AssertionKind::Active
    } else {
        AssertionKind::None
    }
}
