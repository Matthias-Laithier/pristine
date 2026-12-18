pub(super) mod clone;
mod emit;
mod patterns;
pub(super) mod shapes;
mod source;
pub(super) mod structural;

use tree_sitter::Node;

#[cfg(test)]
pub(crate) use source::SYNTAX_RECOVERY_REASON;

pub(super) fn node_str<'a>(content: &'a [u8], node: Node<'_>) -> &'a str {
    content
        .get(node.byte_range())
        .and_then(|bytes| std::str::from_utf8(bytes).ok())
        .unwrap_or_default()
}
