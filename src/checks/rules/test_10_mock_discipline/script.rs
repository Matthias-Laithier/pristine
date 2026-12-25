use tree_sitter::Node;

use crate::checks::testing::suite_b::script_scopes::ScriptResolution;
use crate::reports::findings::Finding;
use crate::syntax::ParsedFile;
use crate::syntax::fields::{child_by_field_id, field_ids};

use super::warning;

const MODULE_MOCK_FIX: &str = "exercise real internal modules and restrict module mocking to external boundaries";
const MODULE_MOCK_METHODS: &[&str] = &["mock", "doMock", "unstable_mockModule"];
const MODULE_MOCK_CALLS: &[&str] = &[
    "vi.mock",
    "vi.doMock",
    "vitest.vi.mock",
    "vitest.vi.doMock",
    "jest.mock",
    "jest.unstable_mockModule",
    "@jest/globals.jest.mock",
    "@jest/globals.jest.unstable_mockModule",
];
const INTERNAL_PREFIXES: &[&str] = &["./", "../", "@/", "~/", "src/"];
const STATIC_ASSET_SUFFIXES: &[&str] = &[
    ".css", ".scss", ".sass", ".less", ".svg", ".png", ".jpg", ".jpeg", ".webp", ".gif", ".ico", ".woff", ".woff2",
    ".json",
];

fn has_static_asset_suffix(path: &str) -> bool {
    let path = path.as_bytes();
    STATIC_ASSET_SUFFIXES.iter().any(|suffix| {
        path.len() >= suffix.len() && path[path.len() - suffix.len()..].eq_ignore_ascii_case(suffix.as_bytes())
    })
}

fn is_internal_code_specifier(specifier: &str) -> bool {
    INTERNAL_PREFIXES.iter().any(|prefix| specifier.starts_with(prefix))
        && !has_static_asset_suffix(specifier.split('?').next().unwrap_or(""))
}

fn internal_specifier<'a>(parsed: &'a ParsedFile, call: Node<'_>) -> Option<&'a str> {
    let arguments = child_by_field_id(call, field_ids(parsed.language).arguments)?;
    if arguments.named_child_count() == 0 {
        return None;
    }
    let first = arguments.named_child(0)?;
    if parsed.kind_of(first) != "string" {
        return None;
    }
    let specifier = parsed
        .node_text(first)
        .trim_matches(|ch| matches!(ch, '"' | '\'' | '`'));
    is_internal_code_specifier(specifier).then_some(specifier)
}

fn is_module_mock_candidate(callee: &str) -> bool {
    callee
        .rsplit_once('.')
        .is_none_or(|(_, tail)| MODULE_MOCK_METHODS.contains(&tail))
}

pub(super) fn mentions_module_mock(text: &str) -> bool {
    (text.contains("vi") || text.contains("jest")) && INTERNAL_PREFIXES.iter().any(|prefix| text.contains(prefix))
}

pub(super) fn is_candidate_call(parsed: &ParsedFile, call: Node<'_>) -> bool {
    internal_specifier(parsed, call).is_some()
}

pub(super) fn script_module_mocks(parsed: &ParsedFile, calls: &[Node<'_>]) -> Vec<Finding> {
    let mut resolution = ScriptResolution::default();
    calls
        .iter()
        .filter_map(|&call| {
            let specifier = internal_specifier(parsed, call)?;
            let callee = parsed.callee_of(call);
            let mocked = is_module_mock_candidate(&callee)
                && MODULE_MOCK_CALLS.contains(&resolution.qualified(parsed, call).as_str());
            if !mocked {
                return None;
            }
            let message = format!("internal module mock '{callee}(\"{specifier}\")'; {MODULE_MOCK_FIX}");
            Some(warning(parsed, call, message))
        })
        .collect()
}
