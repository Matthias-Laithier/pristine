use std::cell::RefCell;
use std::path::Path;

use tree_sitter::{Node, Parser, Tree};

use self::{csr::compute_line_starts, splat::normalized_python_splat_bytes};

pub mod calls;
pub mod constants;
mod csr;
pub mod fields;
pub mod index;
pub mod kinds;
pub mod parsing;
pub mod python_calls;
pub mod python_scopes;
pub mod python_strings;
pub mod python_tests;
pub mod rust_semantics;
pub mod rust_test_scope;
pub mod script_semantics;
pub mod splat;

pub use constants::{
    ANONYMOUS_FUNCTION_KINDS, ASYNC_KINDS, CALL_KINDS, COMMENT_KINDS, COMPREHENSION_KINDS, CONTROL_KINDS,
    DOCSTRING_CONTAINERS, DOCSTRING_LANGUAGES, DOCUMENTATION_PREFIXES, ELSE_CONTAINERS, FUNCTION_KINDS, IF_KINDS,
    LEVEL_KINDS, Language, NAME_BINDING_KINDS, NAMED_FUNCTION_KINDS, NESTED_SCOPE_KINDS,
};
pub use index::{CommentText, FunctionSpan, NodeRef, ParsedFile};
pub use kinds::{kind_id_for, kind_name};
pub use parsing::{is_first_docstring, normalized_script_bytes, parse_file};
pub use rust_test_scope::{is_in_rust_test_scope, is_rust_cfg_test_attribute, is_rust_test_attribute};
pub(crate) use splat::{children_by_field, for_each_named_child, named_children, named_subtree};

#[cfg(test)]
mod tests;

pub type SyntaxNode<'a> = Node<'a>;
pub type SyntaxTree = Tree;

pub mod match_groups {
    use regex::Captures;

    pub fn group_text<'hash>(captures: &Captures<'hash>, group: &str) -> Option<&'hash str> {
        captures.name(group).map(|found| found.as_str())
    }

    pub fn group_text_at<'hash>(captures: &Captures<'hash>, group: usize) -> Option<&'hash str> {
        captures.get(group).map(|found| found.as_str())
    }
}

thread_local! {
    static PY_PARSER: RefCell<Parser> = RefCell::new(make_parser(Language::Python));
    static TS_PARSER: RefCell<Parser> = RefCell::new(make_parser(Language::TypeScript));
    static TSX_PARSER: RefCell<Parser> = RefCell::new(make_parser(Language::Tsx));
    static JS_PARSER: RefCell<Parser> = RefCell::new(make_parser(Language::JavaScript));
    static RUST_PARSER: RefCell<Parser> = RefCell::new(make_parser(Language::Rust));
}

fn make_parser(language: Language) -> Parser {
    let mut parser = Parser::new();
    let _ = parser.set_language(&language.ts_language());
    parser
}

pub fn parse_tree(language: Language, bytes: &[u8]) -> Option<Tree> {
    match language {
        Language::Python => PY_PARSER.with(|parser| parser.borrow_mut().parse(bytes, None)),
        Language::TypeScript => TS_PARSER.with(|parser| parser.borrow_mut().parse(bytes, None)),
        Language::Tsx => TSX_PARSER.with(|parser| parser.borrow_mut().parse(bytes, None)),
        Language::JavaScript => JS_PARSER.with(|parser| parser.borrow_mut().parse(bytes, None)),
        Language::Rust => RUST_PARSER.with(|parser| parser.borrow_mut().parse(bytes, None)),
    }
}

impl ParsedFile {
    pub(crate) fn from_tree(path: String, language: Language, text: String, is_test: bool, tree: Tree) -> Self {
        let line_starts = compute_line_starts(text.as_bytes());
        Self {
            path,
            language,
            text,
            is_test,
            tree,
            line_starts,
            csr: std::sync::OnceLock::new(),
            rust_test_scopes: std::sync::OnceLock::new(),
            import_bindings: std::sync::OnceLock::new(),
            imported_names: std::sync::OnceLock::new(),
            python_parameter_names: std::sync::OnceLock::new(),
            rust_semantics: std::sync::OnceLock::new(),
            script_test_semantics: std::sync::OnceLock::new(),
        }
    }

    pub fn parse(path: String, language: Language, text: String, is_test: bool) -> Result<Self, String> {
        let content = parsing::parser_bytes(&text, language, None);
        let tree = clean_tree(language, &text, content.as_ref())
            .ok_or_else(|| format!("could not parse as {}", language.as_str()))?;
        Ok(Self::from_tree(path, language, text, is_test, tree))
    }

    pub fn functions(&self) -> Vec<FunctionSpan> {
        self.nodes_of(FUNCTION_KINDS)
            .into_iter()
            .map(|node| FunctionSpan {
                name: self.function_name(node).to_string(),
                start_line: line_of(node),
                end_line: node.end_position().row + 1,
            })
            .collect()
    }

    #[inline]
    pub fn root(&self) -> Node<'_> {
        self.tree.root_node()
    }

    #[inline]
    pub fn bytes(&self) -> &[u8] {
        self.text.as_bytes()
    }

    #[inline]
    pub fn is_ascii(&self) -> bool {
        self.text.is_ascii()
    }

    #[inline]
    pub fn pure_path(&self) -> &Path {
        Path::new(&self.path)
    }

    pub fn lines(&self) -> Vec<&str> {
        self.text.lines().collect()
    }

    #[inline]
    pub fn line_count(&self) -> usize {
        if self.text.is_empty() {
            0
        } else {
            self.line_starts.len()
        }
    }

    #[inline]
    pub fn node_text<'a>(&'a self, node: Node<'_>) -> &'a str {
        node_text(self.text.as_str(), node)
    }

    #[inline]
    pub fn text_of<'a>(&'a self, node: Option<Node<'_>>) -> Option<&'a str> {
        node.map(|found| self.node_text(found))
    }

    #[inline]
    pub fn kind_of(&self, node: Node<'_>) -> &'static str {
        kind_name(self.language, node.kind_id())
    }
}

fn clean_tree(language: Language, text: &str, content: &[u8]) -> Option<Tree> {
    let tree = parse_tree(language, content)?;
    if !tree.root_node().has_error() {
        return Some(tree);
    }
    let retried = script_retry(language, text).or_else(|| python_splat_retry(language, content));
    Some(retried.filter(|retry| !retry.root_node().has_error()).unwrap_or(tree))
}

fn script_retry(language: Language, text: &str) -> Option<Tree> {
    let compatibility = parsing::normalized_script_bytes(text, language)?;
    parse_tree(language, &compatibility)
}

fn python_splat_retry(language: Language, content: &[u8]) -> Option<Tree> {
    if language != Language::Python {
        return None;
    }
    let compatibility = normalized_python_splat_bytes(content)?;
    parse_tree(language, &compatibility)
}

pub fn node_text<'a>(text: &'a str, node: Node<'_>) -> &'a str {
    text.get(node.byte_range()).unwrap_or("")
}

#[inline]
pub fn line_of(node: Node<'_>) -> usize {
    node.start_position().row + 1
}
