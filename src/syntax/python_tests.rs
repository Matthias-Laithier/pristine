use std::path::Path;

use tree_sitter::Node;

use super::parsing::typed_subtree_nodes;
use super::{Language, ParsedFile, node_text};

pub const TEST_PREFIXES: &[(&str, &str)] = &[("function_definition", "test"), ("class_definition", "Test")];
pub const PYTEST_CONFTEST: &str = "conftest.py";

pub fn is_test_definition(text: &str, node: Node<'_>) -> bool {
    let Some((_, prefix)) = TEST_PREFIXES.iter().find(|(kind, _)| *kind == node.kind()) else {
        return false;
    };
    node.child_by_field_name("name")
        .map(|name| node_text(text, name))
        .unwrap_or("")
        .starts_with(prefix)
}

pub fn defines_tests(source: &ParsedFile) -> bool {
    let kinds: Vec<_> = TEST_PREFIXES.iter().map(|(kind, _)| *kind).collect();
    source
        .nodes_of(&kinds)
        .into_iter()
        .any(|node| is_test_definition(&source.text, node))
}

pub fn defines_tests_in(text: &str, source: Node<'_>) -> bool {
    let kinds: Vec<_> = TEST_PREFIXES.iter().map(|(kind, _)| *kind).collect();
    typed_subtree_nodes(source, &kinds)
        .into_iter()
        .any(|node| is_test_definition(text, node))
}

pub fn is_python_test_module(parsed: &ParsedFile) -> bool {
    if parsed.language != Language::Python || !parsed.is_test {
        return false;
    }
    let is_conftest = Path::new(&parsed.path).file_name().and_then(|name| name.to_str()) == Some(PYTEST_CONFTEST);
    is_conftest || defines_tests(parsed)
}

impl ParsedFile {
    pub fn defines_tests(&self) -> bool {
        defines_tests(self)
    }

    pub fn is_python_test_module(&self) -> bool {
        is_python_test_module(self)
    }
}
