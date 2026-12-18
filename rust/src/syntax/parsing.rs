use std::borrow::Cow;

use tree_sitter::Node;

use super::{CommentText, FunctionSpan, ParsedFile, children_by_field};

mod bytes;
mod lazy_scanner;
mod naming;
mod nodes;
mod script_bytes;

pub use super::{line_of, node_text};
pub use lazy_scanner::{lazy_keyword_positions, parser_bytes};
pub use naming::HOC_WRAPPERS;
pub use naming::{comment_text, function_name, function_span, script_function_name};
pub use nodes::{
    ASYNC_KEYWORD, JSX_KINDS, MODULE_EXPRESSION_KIND, all_nodes, compact_str, compact_text, is_async, is_docstring,
    is_first_docstring, module_statements, owned_nodes, returns_jsx, subtree_nodes, top_level_statements, typed_nodes,
    typed_subtree_nodes, unwrapped,
};
pub use script_bytes::normalized_script_bytes;

pub const MODULE_WRAPPER_FIELDS: &[(&str, &str)] = &[
    ("export_statement", "declaration"),
    ("decorated_definition", "definition"),
];

pub trait RootSource {
    fn root_node(&self) -> Node<'_>;
}

impl RootSource for ParsedFile {
    fn root_node(&self) -> Node<'_> {
        self.root()
    }
}

impl RootSource for Node<'_> {
    fn root_node(&self) -> Node<'_> {
        *self
    }
}

pub fn root_of(source: &impl RootSource) -> Node<'_> {
    source.root_node()
}

pub fn parse_file(path: String, text: String, language: super::Language, is_test: bool) -> Result<ParsedFile, String> {
    ParsedFile::parse(path, language, text, is_test)
}

impl ParsedFile {
    pub fn top_level_statements(&self) -> Vec<Node<'_>> {
        top_level_statements(self)
    }

    pub fn compact_text<'a>(&'a self, node: Option<Node<'_>>) -> Cow<'a, str> {
        compact_text(&self.text, node)
    }

    pub fn function_name<'a>(&'a self, node: Node<'_>) -> &'a str {
        function_name(&self.text, node)
    }

    pub fn script_function_name<'a>(&'a self, node: Node<'_>) -> Option<&'a str> {
        script_function_name(&self.text, node)
    }

    pub fn function_span(&self, node: Node<'_>) -> FunctionSpan {
        function_span(&self.text, node)
    }

    pub fn comment_text(&self, node: Node<'_>) -> CommentText {
        comment_text(&self.text, node)
    }

    pub fn comments(&self) -> Vec<CommentText> {
        nodes::comments(self)
    }

    pub fn child_nodes_by_field<'a>(&'a self, node: Node<'a>, field: &str) -> Vec<Node<'a>> {
        children_by_field(node, field)
    }
}
