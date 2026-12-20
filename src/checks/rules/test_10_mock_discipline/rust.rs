use std::sync::LazyLock;

use aho_corasick::AhoCorasick;
use memchr::memmem;
use tree_sitter::Node;

use crate::checks::definitions::FileVisitor;
use crate::checks::testing::in_tests_module;
use crate::checks::testing::suite_b::rust_attributes::{attribute_name, is_test_function};
use crate::reports::findings::Finding;
use crate::syntax::{Language, ParsedFile, is_in_rust_test_scope, kind_id_for, named_children};

use super::{over_mocking, warning};

pub(super) const RUST_KINDS: &[&str] = &["function_item", "macro_invocation", "attribute_item"];

const MENTIONED_TOKENS: &[&str] = &["mockall", "Mock", ".expect_"];
const INTERNAL_MARKERS: &[&str] = &["Internal", "Domain", "Core", "Application", "UseCase"];
const INTERNAL_MOCK_FIX: &str = "exercise real internal collaborators and restrict mockall to external boundaries";

static MENTIONED_AC: LazyLock<Option<AhoCorasick>> = LazyLock::new(|| AhoCorasick::new(MENTIONED_TOKENS).ok());

#[derive(Clone, Copy)]
struct MockKindIds {
    function: u16,
    macro_inv: u16,
    attr: u16,
}

impl MockKindIds {
    fn new() -> Self {
        let lang = Language::Rust;
        Self {
            function: kind_id_for(lang, "function_item"),
            macro_inv: kind_id_for(lang, "macro_invocation"),
            attr: kind_id_for(lang, "attribute_item"),
        }
    }
}

fn in_test_scope(parsed: &ParsedFile, node: Node<'_>) -> bool {
    is_in_rust_test_scope(parsed, node) || in_tests_module(parsed, node)
}

fn is_mockall(parsed: &ParsedFile, name: &str) -> bool {
    name.starts_with("mockall::") || parsed.text.contains("use mockall")
}

fn macro_collaborator<'a>(parsed: &'a ParsedFile, invocation: Node<'_>) -> Option<&'a str> {
    let tree = named_children(invocation)
        .into_iter()
        .find(|node| node.kind() == "token_tree")?;
    let name = named_children(tree)
        .into_iter()
        .find(|node| matches!(node.kind(), "identifier" | "type_identifier"))?;
    parsed.text_of(Some(name))
}

fn internal_warning(parsed: &ParsedFile, node: Node<'_>, name: &str, kind: &str) -> Option<Finding> {
    if !INTERNAL_MARKERS.iter().any(|marker| name.contains(marker)) {
        return None;
    }
    let message = format!("internal mock '{name}' with {kind}; {INTERNAL_MOCK_FIX}");
    Some(warning(parsed, node, message))
}

fn internal_macro(parsed: &ParsedFile, invocation: Node<'_>) -> Option<Finding> {
    let macro_name = parsed.text_of(invocation.child_by_field_name("macro"))?;
    if macro_name.rsplit("::").next() != Some("mock")
        || !is_mockall(parsed, macro_name)
        || !in_test_scope(parsed, invocation)
    {
        return None;
    }
    let name = macro_collaborator(parsed, invocation)?;
    internal_warning(parsed, invocation, name, "mockall::mock!")
}

fn attributed_item<'tree>(attribute: Node<'tree>) -> Option<Node<'tree>> {
    std::iter::successors(attribute.next_named_sibling(), |node| node.next_named_sibling())
        .find(|node| !matches!(node.kind(), "attribute_item" | "line_comment" | "block_comment"))
}

fn internal_automock(parsed: &ParsedFile, attribute: Node<'_>) -> Option<Finding> {
    let item = attributed_item(attribute)?;
    let attribute_name = attribute_name(parsed, attribute);
    if attribute_name.rsplit("::").next() != Some("automock")
        || !is_mockall(parsed, attribute_name)
        || !in_test_scope(parsed, item)
    {
        return None;
    }
    let collaborator = item
        .child_by_field_name("name")
        .or_else(|| item.child_by_field_name("type"))?;
    let name = parsed.text_of(Some(collaborator))?;
    internal_warning(parsed, attribute, name, "#[automock]")
}

struct RustMockVisitor<'a> {
    ids: MockKindIds,
    check_internal: bool,
    check_over_mock: bool,
    candidates: Vec<Node<'a>>,
    internal: Vec<Finding>,
}

impl<'a> FileVisitor<'a> for RustMockVisitor<'a> {
    fn visit(&mut self, parsed: &'a ParsedFile, node: Node<'a>) {
        let id = node.kind_id();
        if self.check_over_mock && id == self.ids.function {
            let slice = &parsed.bytes()[node.start_byte()..node.end_byte()];
            if over_mocking::may_reach_limit(slice) && is_test_function(parsed, node) {
                self.candidates.push(node);
            }
        } else if self.check_internal && id == self.ids.macro_inv {
            if let Some(hit) = internal_macro(parsed, node) {
                self.internal.push(hit);
            }
        } else if self.check_internal
            && id == self.ids.attr
            && let Some(hit) = internal_automock(parsed, node)
        {
            self.internal.push(hit);
        }
    }

    fn finish(mut self: Box<Self>, parsed: &'a ParsedFile, out: &mut Vec<Finding>) {
        let mut findings = over_mocking::findings_for_candidates(parsed, self.candidates);
        findings.append(&mut self.internal);
        findings.sort_by_key(|finding| finding.line);
        out.extend(findings);
    }
}

pub(super) fn start_rust<'a>(parsed: &'a ParsedFile) -> Option<Box<dyn FileVisitor<'a> + 'a>> {
    let bytes = parsed.bytes();
    if !MENTIONED_AC.as_ref().is_none_or(|ac| ac.is_match(bytes)) {
        return None;
    }
    let check_internal = memmem::find(bytes, b"mockall").is_some();
    let has_test_attr = memchr::memchr(b'#', bytes).is_some()
        && (memmem::find(bytes, b"test").is_some() || memmem::find(bytes, b"quickcheck").is_some());
    let check_over_mock = has_test_attr && over_mocking::may_reach_limit(bytes);
    if !check_internal && !check_over_mock {
        return None;
    }
    Some(Box::new(RustMockVisitor {
        ids: MockKindIds::new(),
        check_internal,
        check_over_mock,
        candidates: Vec::new(),
        internal: Vec::new(),
    }))
}
