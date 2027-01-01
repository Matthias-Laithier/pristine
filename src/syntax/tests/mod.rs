use tree_sitter::Node;

use crate::syntax::{Language, ParsedFile};

mod test_calls;
mod test_lazy_imports;
mod test_python_splats;
mod test_rust_test_scope;
mod test_rust_test_scope_parity;
mod test_scopes;
mod test_semantics;
mod test_traversal;

fn parse(language: Language, source: &str) -> ParsedFile {
    let path = match language {
        Language::Python => "orders.py",
        Language::TypeScript => "orders.ts",
        Language::Tsx => "orders.tsx",
        Language::JavaScript => "orders.js",
        Language::Rust => "orders.rs",
    };
    ParsedFile::parse(path.to_string(), language, source.to_string(), false).expect("fixture parses")
}

fn parse_at(path: &str, source: &str, is_test: bool) -> ParsedFile {
    ParsedFile::parse(path.to_string(), Language::Python, source.to_string(), is_test).expect("fixture parses")
}

fn first<'a>(nodes: &[Node<'a>], kind: &str) -> Node<'a> {
    nodes
        .iter()
        .copied()
        .find(|node| node.kind() == kind)
        .expect("fixture defines the node kind")
}

fn right_assignment(parsed: &ParsedFile) -> Node<'_> {
    let assignment = first(&parsed.nodes_of(&["assignment"]), "assignment");
    assignment
        .child_by_field_name("right")
        .expect("assignment has a right side")
}
