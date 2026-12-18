mod dependent_oracles;
mod model_clients;
mod nondeterministic;
mod private_access;
mod script_scopes;
mod test_location;
mod timers;
use crate::checks::definitions::{FileCheck, PathCheck};
use crate::syntax::ParsedFile;
use tree_sitter::Node;
pub const FILE_CHECKS: &[FileCheck] = &[
    private_access::CHECK,
    nondeterministic::CHECK,
    dependent_oracles::CHECK,
    model_clients::CHECK,
];
pub const PATH_CHECKS: &[PathCheck] = &[test_location::CHECK];
const TEST_ATTRIBUTES: &[&str] = &["test", "tokio::test", "async_std::test", "rstest"];
fn attributes(item: Node<'_>) -> impl Iterator<Item = Node<'_>> {
    std::iter::successors(item.prev_named_sibling(), |node| node.prev_named_sibling())
        .take_while(|node| matches!(node.kind(), "attribute_item" | "line_comment" | "block_comment"))
        .filter(|node| node.kind() == "attribute_item")
}
fn attribute_name<'a>(parsed: &'a ParsedFile, attribute: Node<'_>) -> &'a str {
    parsed
        .text_of(attribute.named_child(0).and_then(|attribute| attribute.named_child(0)))
        .unwrap_or("")
}
fn is_cfg_test(parsed: &ParsedFile, attribute: Node<'_>) -> bool {
    attribute_name(parsed, attribute) == "cfg"
        && parsed
            .node_text(attribute)
            .chars()
            .filter(|character| !character.is_whitespace())
            .eq("#[cfg(test)]".chars())
}
fn is_test_holder(parsed: &ParsedFile, holder: Node<'_>) -> bool {
    match holder.kind() {
        "function_item" => {
            attributes(holder).any(|attribute| TEST_ATTRIBUTES.contains(&attribute_name(parsed, attribute)))
        }
        "mod_item" => attributes(holder).any(|attribute| is_cfg_test(parsed, attribute)),
        _ => false,
    }
}
fn in_test_context(parsed: &ParsedFile, node: Node<'_>) -> bool {
    parsed.is_test
        || std::iter::successors(node.parent(), |holder| holder.parent()).any(|holder| is_test_holder(parsed, holder))
}
fn in_rust_test_context(parsed: &ParsedFile, node: Node<'_>) -> bool {
    in_test_context(parsed, node)
        || std::iter::successors(node.parent(), |holder| holder.parent()).any(|holder| {
            let tests_module =
                holder.kind() == "mod_item" && parsed.text_of(holder.child_by_field_name("name")) == Some("tests");
            tests_module || attributes(holder).any(|attribute| is_cfg_test(parsed, attribute))
        })
}
#[cfg(test)]
pub(super) fn parse(path: &str, language: crate::syntax::Language, source: &str) -> ParsedFile {
    ParsedFile::parse(
        path.to_string(),
        language,
        source.to_string(),
        crate::files::path_roles::is_test_path(std::path::Path::new(path)),
    )
    .expect("parse fixture")
}
#[cfg(test)]
pub(super) fn lines(findings: &[crate::reports::findings::Finding]) -> Vec<usize> {
    findings.iter().map(|finding| finding.line).collect()
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exports_expected_metadata() {
        let ids: Vec<_> = FILE_CHECKS.iter().map(|check| check.check_id).collect();
        assert_eq!(ids, ["TEST-1", "TEST-3", "TEST-4", "TEST-5"]);
        let path_ids: Vec<_> = PATH_CHECKS.iter().map(|check| check.check_id).collect();
        assert_eq!(path_ids, ["TEST-2"]);
    }
}
