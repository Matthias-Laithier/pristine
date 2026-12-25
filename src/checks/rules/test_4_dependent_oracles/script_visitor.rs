use std::num::NonZeroU16;
use std::sync::LazyLock;

use tree_sitter::Node;

use super::script;
use super::to_finding;
use crate::checks::definitions::FileVisitor;
use crate::checks::testing::suite_a::script_scopes::has_script_test_suffix;
use crate::reports::findings::Finding;
use crate::syntax::{Language, ParsedFile, kind_id_for};

const EXPECT: &[&str] = &["expect", "vitest.expect", "@jest/globals.expect"];
const COMPARISONS: &[&str] = &["equal", "strictEqual"];
const ASSERT_MODULES: &[&str] = &["assert", "assert/strict", "node:assert", "node:assert/strict"];
const SCRIPT_MARKERS: &[&str] = &["toBe", "toEqual", "equal", "strictEqual"];
const ASSERT_SOURCE_MARKERS: &[&str] = &["'assert", "\"assert", "`assert", ":assert"];

fn is_allowed_target(qualified: &str, is_expect: bool) -> bool {
    if is_expect {
        return EXPECT.contains(&qualified);
    }
    let (module, method) = qualified.rsplit_once('.').unwrap_or(("", qualified));
    ASSERT_MODULES.contains(&module) && COMPARISONS.contains(&method)
}

fn test_call_ids(candidates: &[script::Candidate<'_>], callbacks: &[Node<'_>]) -> rustc_hash::FxHashSet<usize> {
    let calls: Vec<Node<'_>> = candidates.iter().map(|candidate| candidate.0).collect();
    crate::checks::testing::suite_a::script_scopes::nodes_in_spans(&calls, callbacks)
        .into_iter()
        .map(|node| node.id())
        .collect()
}

pub(super) fn has_assert_source(parsed: &ParsedFile) -> bool {
    parsed.text.contains("assert") && ASSERT_SOURCE_MARKERS.iter().any(|marker| parsed.text.contains(marker))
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

struct ScriptTautologyVisitor<'a> {
    call_id: u16,
    prop_id: u16,
    prop_field: Option<NonZeroU16>,
    has_assert: bool,
    calls: Vec<Node<'a>>,
    properties: Vec<Node<'a>>,
}

impl<'a> FileVisitor<'a> for ScriptTautologyVisitor<'a> {
    fn visit(&mut self, parsed: &'a ParsedFile, node: Node<'a>) {
        let id = node.kind_id();
        if self.has_assert && id == self.call_id {
            self.calls.push(node);
        } else if !self.has_assert && id == self.prop_id && script::is_matcher_name(parsed.node_text(node)) {
            self.properties.push(node);
        }
    }

    fn finish(self: Box<Self>, parsed: &'a ParsedFile, out: &mut Vec<Finding>) {
        let candidates =
            script::collect_candidates(parsed, &self.calls, &self.properties, self.has_assert, self.prop_field);
        if candidates.is_empty() {
            return;
        }
        let tests = crate::checks::testing::suite_a::script_scopes::script_tests(parsed);
        let in_tests = test_call_ids(&candidates, &tests.callbacks);
        let mut resolution = tests.resolution;
        for (call, target, left, is_expect) in candidates {
            if !in_tests.contains(&call.id()) {
                continue;
            }
            let qualified = resolution.qualified(parsed, target);
            if is_allowed_target(qualified.as_str(), is_expect) {
                let message = format!(
                    "both sides of the assertion are the same expression '{}'",
                    parsed.node_text(left)
                );
                out.push(to_finding(parsed, call, message));
            }
        }
    }
}

pub(super) fn start_script<'a>(parsed: &'a ParsedFile) -> Option<Box<dyn FileVisitor<'a> + 'a>> {
    let has_marker = SCRIPT_MARKERS.iter().any(|marker| parsed.text.contains(marker));
    (parsed.is_test && has_script_test_suffix(parsed.pure_path()) && has_marker).then(|| {
        Box::new(ScriptTautologyVisitor {
            call_id: kind_id_for(parsed.language, "call_expression"),
            prop_id: kind_id_for(parsed.language, "property_identifier"),
            prop_field: property_field_id(parsed.language),
            has_assert: has_assert_source(parsed),
            calls: Vec::new(),
            properties: Vec::new(),
        }) as Box<dyn FileVisitor<'a> + 'a>
    })
}
