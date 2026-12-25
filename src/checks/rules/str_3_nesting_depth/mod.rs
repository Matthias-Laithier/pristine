mod kinds;
mod scopes;
#[cfg(test)]
mod tests;

use std::sync::LazyLock;

use regex::Regex;
use tree_sitter::Node;

use crate::checks::definitions::{CheckLanguages, FileCheck, FileVisitor, FindingScope, NodeVisitor, VisitorFileCheck};
#[cfg(test)]
use crate::checks::rules::RustCoverage;
use crate::reports::findings::{Finding, Limit};
use crate::syntax::fields::{child_by_field_id, field_ids};
use crate::syntax::{LEVEL_KINDS, Language, NAME_BINDING_KINDS, NAMED_FUNCTION_KINDS, ParsedFile};

use scopes::NestingVisitor;

pub const CHECK_ID: &str = "STR-3";
pub const NESTING_LIMIT: Limit = Limit::new(2, 3);
pub(super) const RUST_SCOPE_KINDS: &[&str] = &["impl_item", "mod_item"];

static NESTING_KINDS: LazyLock<Vec<&'static str>> = LazyLock::new(|| {
    let mut kinds = LEVEL_KINDS.to_vec();
    kinds.extend_from_slice(NAMED_FUNCTION_KINDS);
    kinds.extend_from_slice(RUST_SCOPE_KINDS);
    kinds
});

static TEST_FRAMEWORK_CALL: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r"(?s)^(describe|context|suite|it|test|bench|beforeEach|afterEach|beforeAll|afterAll)(\.\w+)*(\(.*\))?$")
        .ok()
});

pub const CHECK: VisitorFileCheck = VisitorFileCheck {
    check: FileCheck {
        check_id: CHECK_ID,
        anchor: FindingScope::EnclosingFunction,
        title: "Nesting Depth",
        summary: concat!(
            "Control-flow nesting depth per function (target 2, hard limit 3); else-if adds no level, a ",
            "comprehension or lambda adds one."
        ),
        languages: CheckLanguages::All,
        run: check_nesting,
    },
    visitor: NodeVisitor::Stateful {
        kinds: visitor_kinds,
        start: start_visitor,
    },
};

#[cfg(test)]
pub const RUST_COVERAGE: Option<RustCoverage> = Some(RustCoverage::production(
    "src/nesting.rs",
    "fn deeply_nested(a: bool, b: bool, c: bool, d: bool) {\n    if a { if b { if c { if d { run(); } } } }\n}\n",
));

pub(super) const TEST_ROOTS: &[&[u8]] = &[
    b"describe",
    b"context",
    b"suite",
    b"it",
    b"test",
    b"bench",
    b"beforeEach",
    b"afterEach",
    b"beforeAll",
    b"afterAll",
];

fn has_trailing_comment(before: &[u8]) -> bool {
    let line_start = before.iter().rposition(|&b| b == b'\n').map_or(0, |i| i + 1);
    let last_line = &before[line_start..];
    last_line.contains(&b'#') || last_line.windows(2).any(|w| w == b"//")
}

fn ends_with_test_callee(before_paren: &[u8]) -> bool {
    let trimmed = before_paren.trim_ascii_end();
    if trimmed.ends_with(b")") || trimmed.ends_with(b">") || trimmed.ends_with(b"*/") {
        return true;
    }
    let start = trimmed
        .iter()
        .rposition(|&b| !(b.is_ascii_alphanumeric() || matches!(b, b'_' | b'$' | b'.')))
        .map_or(0, |i| i + 1);
    let token = &trimmed[start..];
    let root = token.split(|&b| b == b'.').next().unwrap_or(token);
    TEST_ROOTS.contains(&root)
}

pub(super) fn may_be_else_if(text: &str, start: usize) -> bool {
    let Some(prefix) = text.get(..start) else {
        return true;
    };
    let before = prefix.trim_end().trim_end_matches('\u{FEFF}').as_bytes();
    before.ends_with(b"else") || before.ends_with(b"*/") || has_trailing_comment(before)
}

pub(super) fn may_be_bound_function(text: &str, start: usize, has_test_call: bool) -> bool {
    let Some(prefix) = text.get(..start) else {
        return true;
    };
    let before = prefix.trim_end().trim_end_matches('\u{FEFF}').as_bytes();
    if before.ends_with(b"*/") || has_trailing_comment(before) {
        return true;
    }
    match before.last() {
        Some(b'=' | b':' | b'/') => true,
        Some(b'(') => has_test_call && ends_with_test_callee(&before[..before.len() - 1]),
        Some(b',') => has_test_call,
        _ => false,
    }
}

pub(super) fn is_bound_function(parent: Option<Node<'_>>, parsed: &ParsedFile) -> bool {
    let Some(parent) = parent else {
        return false;
    };
    if NAME_BINDING_KINDS.contains(&parent.kind()) {
        return true;
    }
    let fn_field = field_ids(parsed.language).function;
    parent.kind() == "arguments"
        && parent
            .parent()
            .filter(|call| call.kind() == "call_expression")
            .and_then(|call| child_by_field_id(call, fn_field))
            .is_some_and(|function| {
                TEST_FRAMEWORK_CALL
                    .as_ref()
                    .is_some_and(|regex| regex.is_match(parsed.node_text(function)))
            })
}

fn visitor_kinds(_language: Language) -> &'static [&'static str] {
    NESTING_KINDS.as_slice()
}

fn start_visitor<'a>(parsed: &'a ParsedFile) -> Option<Box<dyn FileVisitor<'a> + 'a>> {
    Some(Box::new(NestingVisitor::new(parsed)))
}

fn check_nesting(parsed: &ParsedFile) -> Vec<Finding> {
    CHECK.visitor.run(parsed)
}
