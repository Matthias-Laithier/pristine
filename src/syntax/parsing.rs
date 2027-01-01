use std::borrow::Cow;

use tree_sitter::Node;

use super::{COMMENT_KINDS, CommentText, DOCSTRING_CONTAINERS, FunctionSpan, Language, ParsedFile, children_by_field};

mod bytes;
mod naming;
mod nodes;
mod python_bytes;
mod python_scanner;
mod script_bytes;

pub use super::{line_of, node_text};
pub use naming::HOC_WRAPPERS;
pub use naming::{comment_text, function_name, function_span, script_function_name};
pub use nodes::{
    ASYNC_KEYWORD, JSX_KINDS, MODULE_EXPRESSION_KIND, all_nodes, compact_str, compact_text, is_async,
    module_statements, owned_nodes, returns_jsx, subtree_nodes, top_level_statements, typed_nodes, typed_subtree_nodes,
    unwrapped,
};
pub(crate) use python_bytes::normalized_python_splat_bytes;
pub use python_bytes::parser_bytes;
pub use python_scanner::lazy_keyword_positions;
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
        naming::function_name_for_language(&self.text, node, self.language)
    }

    pub fn script_function_name<'a>(&'a self, node: Node<'_>) -> Option<&'a str> {
        naming::script_function_name_for_language(&self.text, node, self.language)
    }

    pub fn function_span(&self, node: Node<'_>) -> FunctionSpan {
        naming::function_span_for_language(&self.text, node, self.language)
    }

    pub fn comment_text(&self, node: Node<'_>) -> CommentText {
        comment_text(&self.text, node)
    }

    pub fn comments(&self) -> Vec<CommentText> {
        let mut items: Vec<CommentText> = self
            .nodes_of(COMMENT_KINDS)
            .into_iter()
            .map(|node| comment_text(&self.text, node))
            .collect();
        items.extend(docstring_comments(self));
        if items.len() > 1 {
            items.sort_by_key(|comment| comment.line);
        }
        items
    }

    pub fn child_nodes_by_field<'a>(&'a self, node: Node<'a>, field: &str) -> Vec<Node<'a>> {
        children_by_field(node, field)
    }
}

fn first_expression(container: Node<'_>) -> Option<Node<'_>> {
    let first = container.named_child(0)?;
    if first.kind() != MODULE_EXPRESSION_KIND {
        return Some(first);
    }
    if first.named_child_count() != 1 {
        return None;
    }
    first.named_child(0)
}

fn docstring_container(node: Node<'_>) -> Option<Node<'_>> {
    if !matches!(node.kind(), "docstring" | "string") {
        return None;
    }
    let parent = node.parent()?;
    let container = if parent.kind() == MODULE_EXPRESSION_KIND {
        parent.parent()?
    } else {
        parent
    };
    if !DOCSTRING_CONTAINERS.contains(&container.kind()) {
        return None;
    }
    (first_expression(container) == Some(node)).then_some(container)
}

pub fn is_first_docstring(node: Node<'_>) -> bool {
    docstring_container(node).is_some()
}

pub fn is_docstring(node: Node<'_>) -> bool {
    docstring_container(node).is_some()
}

fn docstring_comments(parsed: &ParsedFile) -> Vec<CommentText> {
    if parsed.language != Language::Python {
        return Vec::new();
    }
    parsed
        .nodes_of(DOCSTRING_CONTAINERS)
        .into_iter()
        .filter_map(|container| first_expression(container).filter(|node| is_docstring(*node)))
        .map(|candidate| CommentText {
            line: line_of(candidate),
            text: parsed.node_text(candidate).to_string(),
            is_documentation: true,
        })
        .collect()
}
