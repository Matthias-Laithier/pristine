use crate::reports::findings::Severity;
use tree_sitter::Node;

pub const UNKNOWN_ARGUMENT_KINDS: &[&str] = &["list_splat", "dictionary_splat", "spread_element"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BoundedCall {
    pub bound: &'static str,
    pub position: Option<usize>,
    pub severity: Severity,
    pub fix: &'static str,
}

pub fn has_unknown_argument(arguments: &[Node<'_>]) -> bool {
    arguments
        .iter()
        .any(|argument| UNKNOWN_ARGUMENT_KINDS.contains(&argument.kind()))
}
