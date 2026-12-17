//! Python import statement extraction, implemented directly on the tree-sitter
//! syntax tree instead of `ast.parse`.
//!
//! The walkers are iterative and preserve the Python implementation's ordering:
//! statement-only extraction visits nested containers depth-first from the end
//! of each statement list, while dynamic extraction is breadth-first.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;

use rustc_hash::FxHashMap;
use tree_sitter::{Node, Tree};

use crate::syntax::{Language, parse_tree};

pub const DYNAMIC_IMPORT_FUNCTIONS: &[&str] = &["import_module", "__import__"];
pub const WILDCARD: &str = "*";

const PLAIN_IMPORT_KIND: &str = "import_statement";
const FROM_IMPORT_KIND: &str = "import_from_statement";
const FUTURE_IMPORT_KIND: &str = "future_import_statement";
const WILDCARD_KIND: &str = "wildcard_import";
const CALL_KIND: &str = "call";
const KEYWORD_ARGUMENT_KIND: &str = "keyword_argument";

const BODY_ONLY_KINDS: &[&str] = &[
    "function_definition",
    "class_definition",
    "with_statement",
    "except_clause",
    "case_clause",
];

const BODY_ORELSE_KINDS: &[&str] = &["if_statement", "elif_clause", "for_statement", "while_statement"];

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PythonImport {
    pub line: usize,
    pub level: usize,
    pub module: String,
    pub names: Vec<String>,
}

impl PythonImport {
    pub fn bare(line: usize, level: usize, module: impl Into<String>) -> Self {
        Self {
            line,
            level,
            module: module.into(),
            names: Vec::new(),
        }
    }

    pub fn new(
        line: usize,
        level: usize,
        module: impl Into<String>,
        names: impl IntoIterator<Item = impl Into<String>>,
    ) -> Self {
        Self {
            line,
            level,
            module: module.into(),
            names: names.into_iter().map(Into::into).collect(),
        }
    }
}

struct SessionCache {
    active: usize,
    entries: FxHashMap<String, Rc<Vec<PythonImport>>>,
}

thread_local! {
    static IMPORT_CACHE: RefCell<SessionCache> = RefCell::new(SessionCache {
        active: 0,
        entries: FxHashMap::default(),
    });
}

pub fn enter_import_cache() {
    IMPORT_CACHE.with(|cache| cache.borrow_mut().active += 1);
}

pub fn exit_import_cache() {
    IMPORT_CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        cache.active = cache.active.saturating_sub(1);
        if cache.active == 0 {
            cache.entries.clear();
        }
    });
}

pub fn seed_import_cache(text: &str, imports: Vec<PythonImport>) {
    IMPORT_CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        if cache.active > 0 {
            cache.entries.insert(text.to_string(), Rc::new(imports));
        }
    });
}

fn cached_imports(text: &str) -> Option<Rc<Vec<PythonImport>>> {
    IMPORT_CACHE.with(|cache| {
        let cache = cache.borrow();
        if cache.active == 0 {
            None
        } else {
            cache.entries.get(text).cloned()
        }
    })
}

fn store_imports(text: &str, imports: Vec<PythonImport>) {
    IMPORT_CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        if cache.active > 0 {
            cache.entries.insert(text.to_string(), Rc::new(imports));
        }
    });
}

/// Replace a statement-leading Python 3.15 `lazy` keyword with spaces so that
/// grammars predating the keyword parse the remaining `import` / `from`
/// statement at identical byte offsets and line numbers.
fn blank_lazy_keyword(text: &str) -> std::borrow::Cow<'_, str> {
    if !text.contains("lazy") {
        return std::borrow::Cow::Borrowed(text);
    }
    let bytes = text.as_bytes();
    let mut replacement: Option<Vec<u8>> = None;
    let mut statement_start = 0usize;
    let mut index = 0usize;
    while index < bytes.len() {
        let byte = bytes[index];
        if byte == b'\n' {
            statement_start = index + 1;
            index += 1;
            continue;
        }
        if index == statement_start {
            let mut probe = index;
            while probe < bytes.len() && matches!(bytes[probe], b' ' | b'\t' | b'\x0c') {
                probe += 1;
            }
            if probe + 4 <= bytes.len()
                && &bytes[probe..probe + 4] == b"lazy"
                && (probe == 0 || !is_identifier_byte(bytes[probe - 1]))
            {
                let mut after = probe + 4;
                while after < bytes.len() && matches!(bytes[after], b' ' | b'\t') {
                    after += 1;
                }
                let rest = &bytes[after..];
                let keyword_length = if rest.starts_with(b"import") {
                    Some(6)
                } else if rest.starts_with(b"from") {
                    Some(4)
                } else {
                    None
                };
                if let Some(length) = keyword_length {
                    let boundary = after + length;
                    if boundary >= bytes.len() || !is_identifier_byte(bytes[boundary]) {
                        let buffer = replacement.get_or_insert_with(|| bytes.to_vec());
                        buffer[probe..probe + 4].copy_from_slice(b"    ");
                    }
                }
            }
        }
        if byte == b';' {
            statement_start = index + 1;
        }
        index += 1;
    }
    match replacement {
        Some(buffer) => std::borrow::Cow::Owned(
            String::from_utf8(buffer).unwrap_or_else(|error| String::from_utf8_lossy(error.as_bytes()).into_owned()),
        ),
        None => std::borrow::Cow::Borrowed(text),
    }
}

fn is_identifier_byte(byte: u8) -> bool {
    byte == b'_' || byte.is_ascii_alphanumeric() || byte >= 0x80
}

/// Parse Python source, transparently handling the Python 3.15 `lazy` keyword.
/// Returns `None` when tree-sitter reports a syntax error, matching
/// `ast.parse` failures.
pub fn parse_python_ast(text: &str) -> Option<Tree> {
    let bytes = blank_lazy_keyword(text);
    let tree = parse_tree(Language::Python, bytes.as_bytes())?;
    if tree.root_node().has_error() {
        return None;
    }
    Some(tree)
}

fn node_text<'a>(text: &'a str, node: Node<'_>) -> &'a str {
    text.get(node.byte_range()).unwrap_or("")
}

fn named_children(node: Node<'_>) -> Vec<Node<'_>> {
    let mut cursor = node.walk();
    node.named_children(&mut cursor).collect()
}

fn field_children<'t>(node: Node<'t>, field: &str) -> Vec<Node<'t>> {
    let mut cursor = node.walk();
    node.children_by_field_name(field, &mut cursor).collect()
}

fn called_name(text: &str, call: Node<'_>) -> Option<String> {
    let function = call.child_by_field_name("function")?;
    match function.kind() {
        "attribute" => function
            .child_by_field_name("attribute")
            .map(|node| node_text(text, node).to_string()),
        "identifier" => Some(node_text(text, function).to_string()),
        _ => None,
    }
}

fn string_literal_value(text: &str, node: Node<'_>) -> Option<String> {
    if node.kind() != "string" {
        return None;
    }
    for child in named_children(node) {
        if child.kind() == "interpolation" {
            return None;
        }
    }
    let raw = node_text(text, node);
    let quote_index = raw.find(['\'', '"'])?;
    let prefix = &raw[..quote_index];
    if prefix.bytes().any(|byte| matches!(byte, b'b' | b'f' | b'B' | b'F')) {
        return None;
    }
    let quote = raw.as_bytes()[quote_index];
    let rest = &raw[quote_index..];
    let triple =
        rest.len() >= 3 && rest.as_bytes()[0] == quote && rest.as_bytes()[1] == quote && rest.as_bytes()[2] == quote;
    let delimiter = if triple { 3 } else { 1 };
    if rest.len() < delimiter * 2 {
        return None;
    }
    let end = rest.len() - delimiter;
    let content = &rest[delimiter..end];
    Some(unescape_python_string(content))
}

fn unescape_python_string(content: &str) -> String {
    if !content.contains('\\') {
        return content.to_string();
    }
    let mut out = String::with_capacity(content.len());
    let mut chars = content.chars();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            out.push(ch);
            continue;
        }
        let Some(escaped) = chars.next() else {
            out.push('\\');
            break;
        };
        match escaped {
            'n' => out.push('\n'),
            't' => out.push('\t'),
            'r' => out.push('\r'),
            '\\' => out.push('\\'),
            '\'' => out.push('\''),
            '"' => out.push('"'),
            '\n' => {}
            other => {
                out.push('\\');
                out.push(other);
            }
        }
    }
    out
}

fn literal_module_argument(text: &str, call: Node<'_>) -> Option<String> {
    let arguments = call.child_by_field_name("arguments")?;
    let first = named_children(arguments)
        .into_iter()
        .find(|child| child.kind() != KEYWORD_ARGUMENT_KIND)?;
    let module = string_literal_value(text, first)?;
    if module.is_empty() || module.starts_with('.') {
        return None;
    }
    Some(module)
}

fn split_relative_module(raw: &str) -> (usize, &str) {
    let level = raw.bytes().take_while(|byte| *byte == b'.').count();
    (level, &raw[level..])
}

fn import_alias_name<'a>(text: &'a str, node: Node<'_>) -> &'a str {
    if node.kind() == "aliased_import" {
        node.child_by_field_name("name")
            .map(|name| node_text(text, name))
            .unwrap_or("")
    } else {
        node_text(text, node)
    }
}

fn from_import(text: &str, node: Node<'_>) -> PythonImport {
    let (level, module) = node
        .child_by_field_name("module_name")
        .map(|module| split_relative_module(node_text(text, module)))
        .unwrap_or((0, ""));
    let mut aliases: Vec<&str> = field_children(node, "name")
        .into_iter()
        .map(|name| import_alias_name(text, name))
        .collect();
    let wildcard = named_children(node)
        .into_iter()
        .any(|child| child.kind() == WILDCARD_KIND);
    if wildcard && !aliases.is_empty() {
        aliases.push(WILDCARD);
    }
    let names: Vec<String> = if wildcard && aliases.is_empty() {
        Vec::new()
    } else if aliases.len() == 1 {
        let first = aliases[0];
        if first == WILDCARD {
            Vec::new()
        } else {
            vec![first.to_string()]
        }
    } else {
        aliases
            .into_iter()
            .filter(|name| *name != WILDCARD)
            .map(str::to_string)
            .collect()
    };
    PythonImport {
        line: node.start_position().row + 1,
        level,
        module: module.to_string(),
        names,
    }
}

fn future_from_import(text: &str, node: Node<'_>) -> PythonImport {
    let mut statement = from_import(text, node);
    statement.level = 0;
    statement.module = String::from("__future__");
    statement
}

fn push_plain_imports(text: &str, node: Node<'_>, found: &mut Vec<PythonImport>) {
    let line = node.start_position().row + 1;
    for name in field_children(node, "name") {
        found.push(PythonImport {
            line,
            level: 0,
            module: import_alias_name(text, name).to_string(),
            names: Vec::new(),
        });
    }
}

fn push_statement_list<'a>(pending: &mut Vec<Node<'a>>, statements: Vec<Node<'a>>) {
    pending.extend(statements);
}

fn push_block<'a>(pending: &mut Vec<Node<'a>>, block: Option<Node<'a>>) {
    if let Some(block) = block {
        push_statement_list(pending, named_children(block));
    }
}

fn push_nested<'a>(node: Node<'a>, pending: &mut Vec<Node<'a>>) {
    match node.kind() {
        "decorated_definition" => {
            if let Some(definition) = node.child_by_field_name("definition") {
                pending.push(definition);
            }
        }
        kind if BODY_ONLY_KINDS.contains(&kind) => match kind {
            "function_definition" | "class_definition" | "with_statement" => {
                push_block(pending, node.child_by_field_name("body"));
            }
            "case_clause" => {
                push_block(pending, node.child_by_field_name("consequence"));
            }
            "except_clause" => {
                let block = named_children(node).into_iter().find(|child| child.kind() == "block");
                push_block(pending, block);
            }
            _ => {}
        },
        kind if BODY_ORELSE_KINDS.contains(&kind) => {
            let body = if kind == "if_statement" || kind == "elif_clause" {
                "consequence"
            } else {
                "body"
            };
            push_block(pending, node.child_by_field_name(body));
            for alternative in field_children(node, "alternative") {
                match alternative.kind() {
                    "else_clause" => push_block(pending, alternative.child_by_field_name("body")),
                    _ => pending.push(alternative),
                }
            }
        }
        "try_statement" => {
            push_block(pending, node.child_by_field_name("body"));
            let mut handlers = Vec::new();
            let mut else_block = None;
            let mut finally_block = None;
            for child in named_children(node) {
                match child.kind() {
                    "except_clause" => handlers.push(child),
                    "else_clause" => else_block = child.child_by_field_name("body"),
                    "finally_clause" => {
                        finally_block = named_children(child).into_iter().find(|inner| inner.kind() == "block");
                    }
                    _ => {}
                }
            }
            push_block(pending, else_block);
            push_block(pending, finally_block);
            pending.extend(handlers);
        }
        "match_statement" => {
            if let Some(block) = node.child_by_field_name("body") {
                push_statement_list(pending, named_children(block));
            }
        }
        _ => {}
    }
}

fn extract_statement_imports(text: &str, root: Node<'_>) -> Vec<PythonImport> {
    let mut found = Vec::new();
    let mut pending: Vec<Node<'_>> = named_children(root);
    while let Some(node) = pending.pop() {
        match node.kind() {
            PLAIN_IMPORT_KIND => push_plain_imports(text, node, &mut found),
            FROM_IMPORT_KIND => found.push(from_import(text, node)),
            FUTURE_IMPORT_KIND => found.push(future_from_import(text, node)),
            _ => push_nested(node, &mut pending),
        }
    }
    found
}

fn extract_dynamic_imports(text: &str, root: Node<'_>) -> Vec<PythonImport> {
    let mut found = Vec::new();
    let mut todo: VecDeque<Node<'_>> = VecDeque::new();
    todo.push_back(root);
    while let Some(node) = todo.pop_front() {
        match node.kind() {
            FROM_IMPORT_KIND => {
                found.push(from_import(text, node));
                continue;
            }
            FUTURE_IMPORT_KIND => {
                found.push(future_from_import(text, node));
                continue;
            }
            PLAIN_IMPORT_KIND => {
                push_plain_imports(text, node, &mut found);
                continue;
            }
            CALL_KIND => {
                if let Some(name) = called_name(text, node) {
                    if DYNAMIC_IMPORT_FUNCTIONS.contains(&name.as_str()) {
                        if let Some(module) = literal_module_argument(text, node) {
                            found.push(PythonImport {
                                line: node.start_position().row + 1,
                                level: 0,
                                module,
                                names: Vec::new(),
                            });
                        }
                    }
                }
            }
            _ => {}
        }
        todo.extend(named_children(node));
    }
    found
}

/// Unicode NFKC compatibility forms that can hide `import_module` /
/// `__import__` from a plain substring search. Full NFKC is not needed for
/// identifiers: the only compatibility characters Python accepts in
/// identifiers are letter/mark forms, not ASCII punctuation.
pub fn may_import_dynamically(text: &str) -> bool {
    if text.contains("import_module") || text.contains("__import__") {
        return true;
    }
    if text.is_ascii() {
        return false;
    }
    let normalized = normalize_compatibility(text);
    normalized.contains("import_module") || normalized.contains("__import__")
}

fn normalize_compatibility(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '\u{FF01}'..='\u{FF5E}' => {
                out.push(char::from_u32(ch as u32 - 0xFEE0).unwrap_or(ch));
            }
            _ => out.push(ch),
        }
    }
    out
}

pub fn may_have_imports(text: &str) -> bool {
    text.contains("import") || (!text.is_ascii() && may_import_dynamically(text))
}

fn extract_imports(text: &str, root: Node<'_>) -> Vec<PythonImport> {
    if may_import_dynamically(text) {
        extract_dynamic_imports(text, root)
    } else {
        extract_statement_imports(text, root)
    }
}

/// Extract imports from an already parsed tree. The tree must have been produced
/// from the same text (or from [`parse_python_ast`], which preserves offsets).
pub fn python_imports_with_tree(text: &str, tree: &Tree) -> Vec<PythonImport> {
    if !may_have_imports(text) {
        return Vec::new();
    }
    // A tree parsed from the original text may contain error recovery around a
    // Python 3.15 `lazy` keyword; re-parse with offset-preserving blanking.
    if text.contains("lazy") {
        return python_imports(text);
    }
    if let Some(cached) = cached_imports(text) {
        return (*cached).clone();
    }
    let found = extract_imports(text, tree.root_node());
    store_imports(text, found.clone());
    found
}

/// Extract all import statements and dynamic literal imports.
pub fn python_imports(text: &str) -> Vec<PythonImport> {
    if !may_have_imports(text) {
        return Vec::new();
    }
    if let Some(cached) = cached_imports(text) {
        return (*cached).clone();
    }
    let Some(tree) = parse_python_ast(text) else {
        store_imports(text, Vec::new());
        return Vec::new();
    };
    let found = extract_imports(text, tree.root_node());
    store_imports(text, found.clone());
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn imports(text: &str) -> Vec<PythonImport> {
        python_imports(text)
    }

    fn imp(line: usize, level: usize, module: &str) -> PythonImport {
        PythonImport::new(line, level, module, Vec::<String>::new())
    }

    #[test]
    fn plain_and_from_imports() {
        let found = imports("import os, sys as system\nfrom pkg.mod import first, second as alias\n");
        assert_eq!(
            found,
            vec![
                PythonImport::new(2, 0, "pkg.mod", ["first", "second"]),
                imp(1, 0, "os"),
                imp(1, 0, "sys"),
            ]
        );
    }

    #[test]
    fn relative_and_wildcard_imports() {
        let found = imports("from . import local\nfrom ..pkg import *\nfrom .mod import thing\n");
        assert_eq!(
            found,
            vec![
                PythonImport::new(3, 1, "mod", ["thing"]),
                imp(2, 2, "pkg"),
                PythonImport::new(1, 1, "", ["local"]),
            ]
        );
    }

    #[test]
    fn parenthesized_and_continued_imports() {
        let found = imports("from pkg import (\n    one,\n    two,\n)\nfrom other import a, \\\n    b\n");
        assert!(found.contains(&PythonImport::new(1, 0, "pkg", ["one", "two"])));
        assert!(found.contains(&PythonImport::new(5, 0, "other", ["a", "b"])));
    }

    #[test]
    fn future_imports() {
        let found = imports("from __future__ import annotations\n");
        assert_eq!(found, vec![PythonImport::new(1, 0, "__future__", ["annotations"])]);
    }

    #[test]
    fn nested_containers_are_visited() {
        let source = "import a\nif flag:\n    import b\nelse:\n    import c\n";
        let found = imports(source);
        assert!(found.contains(&imp(1, 0, "a")));
        assert!(found.contains(&imp(3, 0, "b")));
        assert!(found.contains(&imp(5, 0, "c")));
    }

    #[test]
    fn try_handlers_and_finally_are_visited() {
        let source = "try:\n    import a\nexcept Exception:\n    import b\nfinally:\n    import c\n";
        let found = imports(source);
        for module in ["a", "b", "c"] {
            assert!(found.iter().any(|statement| statement.module == module));
        }
    }

    #[test]
    fn match_case_imports_are_visited() {
        let source = "match value:\n    case 1:\n        import a\n    case _:\n        import b\n";
        let found = imports(source);
        assert!(found.iter().any(|statement| statement.module == "a"));
        assert!(found.iter().any(|statement| statement.module == "b"));
    }

    #[test]
    fn dynamic_imports_are_found() {
        let source = "import importlib\nfrom importlib import import_module\nx = importlib.import_module('a.b')\ny = __import__(\"c\")\nz = import_module('')\n";
        let found = imports(source);
        let modules: Vec<&str> = found.iter().map(|statement| statement.module.as_str()).collect();
        assert!(modules.contains(&"a.b"));
        assert!(modules.contains(&"c"));
        assert!(!modules.contains(&""));
        // The plain imports are preserved as well.
        assert!(modules.contains(&"importlib"));
    }

    #[test]
    fn lazy_python_imports_are_extracted() {
        let found = imports("lazy import heavy\nlazy from pkg import thing\n");
        assert!(found.contains(&imp(1, 0, "heavy")));
        assert!(found.contains(&PythonImport::new(2, 0, "pkg", ["thing"])));
    }

    #[test]
    fn lazy_imports_inside_blocks_are_extracted() {
        let found = imports("def f():\n    lazy import heavy\n    lazy from pkg import thing\n");
        assert!(found.contains(&imp(2, 0, "heavy")));
        assert!(found.contains(&PythonImport::new(3, 0, "pkg", ["thing"])));
    }

    #[test]
    fn invalid_python_yields_no_imports() {
        assert!(imports("def broken(:\n    import os\n").is_empty());
    }

    #[test]
    fn may_have_imports_is_a_cheap_gate() {
        assert!(!may_have_imports("x = 1\n"));
        assert!(may_have_imports("import os\n"));
        assert!(may_have_imports("x = __import__('a')\n"));
    }

    #[test]
    fn caching_roundtrip_and_seed() {
        enter_import_cache();
        let first = imports("import cached\n");
        seed_import_cache("import seeded\n", vec![imp(1, 0, "seeded")]);
        assert_eq!(imports("import seeded\n")[0].module, "seeded");
        assert_eq!(first.len(), 1);
        exit_import_cache();
    }

    #[test]
    fn preprocessed_lazy_text_keeps_offsets() {
        let source = "lazy import heavy\nx = 'lazy import text'\n";
        let processed = blank_lazy_keyword(source);
        assert_eq!(processed.len(), source.len());
        assert!(processed.starts_with("     import"));
        let tree = parse_tree(Language::Python, processed.as_bytes()).expect("tree");
        assert!(!tree.root_node().has_error());
        // Extraction reads names from the original text; offsets line up.
        let found = python_imports_with_tree(source, &tree);
        assert_eq!(found, vec![imp(1, 0, "heavy")]);
    }
}
