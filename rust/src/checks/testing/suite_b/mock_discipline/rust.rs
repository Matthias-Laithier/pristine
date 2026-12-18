use tree_sitter::Node;

use crate::checks::testing::suite_b::rust_attributes::{TEST_ATTRIBUTES, attribute_name, attributes, has_attribute};
use crate::reports::findings::Finding;
use crate::syntax::{ParsedFile, named_children};

use super::{over_mocking, warning};

const MENTIONED_TOKENS: &[&str] = &["mockall", "Mock", ".expect_"];
const INTERNAL_MARKERS: &[&str] = &["Internal", "Domain", "Core", "Application", "UseCase"];
const INTERNAL_MOCK_FIX: &str = "exercise real internal collaborators and restrict mockall to external boundaries";

fn is_cfg_test(parsed: &ParsedFile, attribute: Node<'_>) -> bool {
    attribute_name(parsed, attribute) == "cfg"
        && parsed
            .node_text(attribute)
            .chars()
            .filter(|character| !character.is_whitespace())
            .eq("#[cfg(test)]".chars())
}

fn is_test_holder(parsed: &ParsedFile, holder: Node<'_>) -> bool {
    let tests_module =
        holder.kind() == "mod_item" && parsed.text_of(holder.child_by_field_name("name")) == Some("tests");
    tests_module
        || has_attribute(parsed, holder, TEST_ATTRIBUTES)
        || attributes(holder)
            .iter()
            .any(|attribute| is_cfg_test(parsed, *attribute))
}

fn in_test_scope(parsed: &ParsedFile, node: Node<'_>) -> bool {
    parsed.is_test || std::iter::successors(Some(node), |item| item.parent()).any(|item| is_test_holder(parsed, item))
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

fn internal_findings(parsed: &ParsedFile) -> Vec<Finding> {
    parsed
        .nodes_of(&["macro_invocation", "attribute_item"])
        .into_iter()
        .filter_map(|node| {
            if node.kind() == "macro_invocation" {
                internal_macro(parsed, node)
            } else {
                internal_automock(parsed, node)
            }
        })
        .collect()
}

pub(super) fn run(parsed: &ParsedFile) -> Vec<Finding> {
    if !MENTIONED_TOKENS.iter().any(|token| parsed.text.contains(token)) {
        return Vec::new();
    }
    let mut findings = over_mocking::findings(parsed);
    findings.extend(internal_findings(parsed));
    findings.sort_by_key(|finding| finding.line);
    findings
}
