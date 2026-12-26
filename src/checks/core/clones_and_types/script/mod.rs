pub(crate) mod clone;
mod emit;
mod patterns;
pub(super) mod shapes;
mod source;
pub(crate) mod structural;

use tree_sitter::Node;

#[cfg(test)]
pub(crate) use source::SYNTAX_RECOVERY_REASON;

pub(super) fn node_str<'a>(text: &'a str, node: Node<'_>) -> &'a str {
    text.get(node.byte_range()).unwrap_or_default()
}
