use tree_sitter::Node;

use crate::checks::boundaries::execution_a::common;
use crate::reports::findings::Finding;
use crate::syntax::{ParsedFile, line_of};

pub(super) const CHECK_ID: &str = "SAFE-18";

pub(super) fn retry(parsed: &ParsedFile, loop_node: Node<'_>, fix: &str) -> Finding {
    common::finding(
        parsed,
        CHECK_ID,
        line_of(loop_node),
        format!("hand-rolled retry loop; {fix}"),
    )
}
