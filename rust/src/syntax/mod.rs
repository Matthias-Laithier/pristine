use std::cell::RefCell;
use std::collections::HashMap;
use std::path::Path;

use tree_sitter::{Language as TsLanguage, Node, Parser, Tree};

pub mod calls;
pub mod match_groups;
pub mod parsing;
pub mod python_calls;
pub mod python_scopes;
pub mod python_strings;
pub mod python_tests;

pub use parsing::{is_first_docstring, normalized_script_bytes, parse_file};

#[cfg(test)]
mod tests;

pub type SyntaxNode<'a> = Node<'a>;
pub type SyntaxTree = Tree;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Language {
    Python,
    TypeScript,
    Tsx,
    JavaScript,
}

impl Language {
    pub fn from_path(path: &Path) -> Option<Self> {
        let ext = path.extension()?.to_str()?.to_ascii_lowercase();
        match ext.as_str() {
            "py" | "pyi" => Some(Self::Python),
            "ts" | "mts" | "cts" => Some(Self::TypeScript),
            "tsx" => Some(Self::Tsx),
            "js" | "jsx" | "mjs" | "cjs" => Some(Self::JavaScript),
            _ => None,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Python => "python",
            Self::TypeScript => "typescript",
            Self::Tsx => "tsx",
            Self::JavaScript => "javascript",
        }
    }

    pub const fn is_script(self) -> bool {
        matches!(self, Self::TypeScript | Self::Tsx | Self::JavaScript)
    }

    pub fn ts_language(self) -> TsLanguage {
        match self {
            Self::Python => tree_sitter_python::LANGUAGE.into(),
            Self::TypeScript => tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
            Self::Tsx => tree_sitter_typescript::LANGUAGE_TSX.into(),
            Self::JavaScript => tree_sitter_javascript::LANGUAGE.into(),
        }
    }
}

thread_local! {
    static PY_PARSER: RefCell<Parser> = RefCell::new(make_parser(Language::Python));
    static TS_PARSER: RefCell<Parser> = RefCell::new(make_parser(Language::TypeScript));
    static TSX_PARSER: RefCell<Parser> = RefCell::new(make_parser(Language::Tsx));
    static JS_PARSER: RefCell<Parser> = RefCell::new(make_parser(Language::JavaScript));
}

fn make_parser(lang: Language) -> Parser {
    let mut parser = Parser::new();
    parser
        .set_language(&lang.ts_language())
        .expect("bundled tree-sitter grammar must match runtime ABI");
    parser
}

pub fn parse_tree(lang: Language, bytes: &[u8]) -> Option<Tree> {
    match lang {
        Language::Python => PY_PARSER.with(|p| p.borrow_mut().parse(bytes, None)),
        Language::TypeScript => TS_PARSER.with(|p| p.borrow_mut().parse(bytes, None)),
        Language::Tsx => TSX_PARSER.with(|p| p.borrow_mut().parse(bytes, None)),
        Language::JavaScript => JS_PARSER.with(|p| p.borrow_mut().parse(bytes, None)),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FunctionSpan {
    pub name: String,
    pub start_line: usize,
    pub end_line: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommentText {
    pub line: usize,
    pub text: String,
    pub is_documentation: bool,
}

pub const IF_KINDS: &[&str] = &["if_statement"];
pub const ELSE_CONTAINERS: &[&str] = &["else_clause", "else"];
pub const CONTROL_KINDS: &[&str] = &[
    "for_statement",
    "for_in_statement",
    "while_statement",
    "do_statement",
    "try_statement",
    "with_statement",
    "match_statement",
    "switch_statement",
];
pub const COMPREHENSION_KINDS: &[&str] = &[
    "list_comprehension",
    "set_comprehension",
    "dictionary_comprehension",
    "generator_expression",
];
pub const LEVEL_KINDS: &[&str] = &[
    "if_statement",
    "for_statement",
    "for_in_statement",
    "while_statement",
    "do_statement",
    "try_statement",
    "with_statement",
    "match_statement",
    "switch_statement",
    "lambda",
    "arrow_function",
    "function_expression",
    "list_comprehension",
    "set_comprehension",
    "dictionary_comprehension",
    "generator_expression",
];
pub const NAMED_FUNCTION_KINDS: &[&str] = &[
    "function_definition",
    "function_declaration",
    "generator_function_declaration",
    "method_definition",
];
pub const ANONYMOUS_FUNCTION_KINDS: &[&str] = &["lambda", "arrow_function", "function_expression"];
pub const FUNCTION_KINDS: &[&str] = &[
    "function_definition",
    "function_declaration",
    "generator_function_declaration",
    "method_definition",
    "lambda",
    "arrow_function",
    "function_expression",
];
pub const NESTED_SCOPE_KINDS: &[&str] = &[
    "function_definition",
    "function_declaration",
    "generator_function_declaration",
    "method_definition",
    "lambda",
    "arrow_function",
    "function_expression",
    "class_definition",
];
pub const ASYNC_KINDS: &[&str] = &[
    "function_definition",
    "for_statement",
    "with_statement",
    "function_declaration",
    "function_expression",
    "arrow_function",
    "method_definition",
];
pub const CALL_KINDS: &[&str] = &["call", "call_expression"];
pub const COMMENT_KINDS: &[&str] = &["comment", "line_comment", "block_comment"];
pub const DOCUMENTATION_PREFIXES: &[&str] = &["///", "//!", "/**", "/*!"];
pub const DOCSTRING_CONTAINERS: &[&str] = &["module", "block"];
pub const DOCSTRING_LANGUAGES: &[Language] = &[Language::Python];
pub const NAME_BINDING_KINDS: &[&str] = &[
    "variable_declarator",
    "assignment",
    "assignment_expression",
    "pair",
    "public_field_definition",
    "field_definition",
];

/// Compact index entry for O(log N) safe node lookup without re-walking the CST.
#[derive(Debug, Clone, Copy)]
pub struct NodeRef {
    pub start: u32,
    pub end: u32,
    pub id: usize,
    pub preorder: u32,
}

/// Parsed representation of a single source file.
/// Zero-copy over `text` and `tree`.
pub struct ParsedFile {
    pub path: String,
    pub language: Language,
    pub text: String,
    pub is_test: bool,
    pub tree: Tree,
    /// Byte offsets where each 0-based line starts.
    pub line_starts: Vec<usize>,
    /// Pre-indexed named node counts by tree-sitter `kind_id` (O(1) lookup, zero hashing).
    pub kind_counts: Vec<usize>,
    /// Pre-indexed named node spans by tree-sitter `kind_id` in pre-order.
    pub kind_refs: Vec<Vec<NodeRef>>,
    /// Total named nodes in the tree.
    pub total_named: usize,
}

impl ParsedFile {
    pub fn parse(path: String, language: Language, text: String, is_test: bool) -> Result<Self, String> {
        let content = parsing::parser_bytes(&text, language, None);
        let mut tree = parse_tree(language, content.as_ref())
            .ok_or_else(|| format!("could not parse as {}", language.as_str()))?;
        if tree.root_node().has_error()
            && let Some(compat) = parsing::normalized_script_bytes(&text, language)
            && let Some(retry) = parse_tree(language, &compat)
            && !retry.root_node().has_error()
        {
            tree = retry;
        } else if tree.root_node().has_error()
            && language == Language::Python
            && let Some(compat) = normalized_python_splat_bytes(content.as_ref())
            && let Some(retry) = parse_tree(language, &compat)
            && !retry.root_node().has_error()
        {
            tree = retry;
        }
        let line_starts = compute_line_starts(text.as_bytes());
        let kind_count = tree.language().node_kind_count();
        let mut kind_counts = vec![0usize; kind_count];
        let mut kind_refs = vec![Vec::new(); kind_count];
        let mut total_named = 0usize;
        if !tree.root_node().has_error() {
            let mut cursor = tree.walk();
            total_named = walk_named_index(&mut cursor, &mut kind_counts, &mut kind_refs);
        }
        Ok(Self {
            path,
            language,
            text,
            is_test,
            tree,
            line_starts,
            kind_counts,
            kind_refs,
            total_named,
        })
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

    /// Returns 1-based line slice without trailing `\r` or `\n`.
    #[inline]
    pub fn line_str(&self, one_based_line: usize) -> Option<&str> {
        if one_based_line == 0 || one_based_line > self.line_starts.len() {
            return None;
        }
        let idx = one_based_line - 1;
        let start = self.line_starts[idx];
        let end = if idx + 1 < self.line_starts.len() {
            self.line_starts[idx + 1]
        } else {
            self.text.len()
        };
        let slice = &self.text[start..end];
        Some(slice.trim_end_matches(&['\r', '\n'][..]))
    }

    /// Zero-copy slice of node text.
    #[inline]
    pub fn node_text<'a>(&'a self, node: Node<'_>) -> &'a str {
        node_text(self.text.as_str(), node)
    }

    #[inline]
    pub fn text_of<'a>(&'a self, node: Option<Node<'_>>) -> Option<&'a str> {
        node.map(|found| self.node_text(found))
    }

    #[inline]
    pub fn has_kind(&self, kind: &str) -> bool {
        let id = self.tree.language().id_for_node_kind(kind, true) as usize;
        id > 0 && self.kind_counts.get(id).copied().unwrap_or(0) > 0
    }

    /// Fast pre-order lookup of all named nodes matching any kind in `kinds`.
    pub fn nodes_of<'a>(&'a self, kinds: &[&str]) -> Vec<Node<'a>> {
        let lang = self.tree.language();
        if kinds.len() == 1 {
            let id = lang.id_for_node_kind(kinds[0], true);
            if id == 0 {
                return Vec::new();
            }
            let Some(refs) = self.kind_refs.get(id as usize) else {
                return Vec::new();
            };
            if refs.is_empty() {
                return Vec::new();
            }
            if refs.len() * 4 <= self.total_named {
                let root = self.root();
                let mut out = Vec::with_capacity(refs.len());
                let mut ok = true;
                for &r in refs {
                    if let Some(node) = resolve_node_ref(root, r) {
                        out.push(node);
                    } else {
                        ok = false;
                        break;
                    }
                }
                if ok {
                    return out;
                }
            }
            let mut out = Vec::with_capacity(refs.len());
            let mut cursor = self.tree.walk();
            collect_matching_ids(&mut cursor, &[id], &mut out);
            return out;
        }

        let mut ids: Vec<u16> = Vec::with_capacity(kinds.len());
        let mut cap = 0usize;
        for &k in kinds {
            let id = lang.id_for_node_kind(k, true);
            if id != 0 {
                let n = self.kind_counts.get(id as usize).copied().unwrap_or(0);
                if n > 0 && !ids.contains(&id) {
                    ids.push(id);
                    cap += n;
                }
            }
        }
        if cap == 0 {
            return Vec::new();
        }
        if ids.len() == 1 {
            let id = ids[0];
            let refs = &self.kind_refs[id as usize];
            if refs.len() * 4 <= self.total_named {
                let root = self.root();
                let mut out = Vec::with_capacity(refs.len());
                let mut ok = true;
                for &r in refs {
                    if let Some(node) = resolve_node_ref(root, r) {
                        out.push(node);
                    } else {
                        ok = false;
                        break;
                    }
                }
                if ok {
                    return out;
                }
            }
        } else if cap * 4 <= self.total_named {
            let root = self.root();
            let mut indexed: Vec<(u32, Node<'a>)> = Vec::with_capacity(cap);
            let mut ok = true;
            'outer: for &id in &ids {
                for &r in &self.kind_refs[id as usize] {
                    if let Some(node) = resolve_node_ref(root, r) {
                        indexed.push((r.preorder, node));
                    } else {
                        ok = false;
                        break 'outer;
                    }
                }
            }
            if ok {
                indexed.sort_unstable_by_key(|(pos, _)| *pos);
                return indexed.into_iter().map(|(_, n)| n).collect();
            }
        }
        let mut out = Vec::with_capacity(cap);
        let mut cursor = self.tree.walk();
        collect_matching_ids(&mut cursor, &ids, &mut out);
        out
    }

    pub fn nodes_by_type(&self) -> HashMap<String, Vec<Node<'_>>> {
        let mut grouped: HashMap<String, Vec<Node<'_>>> = HashMap::new();
        for node in self.all_named_nodes() {
            grouped.entry(node.kind().to_string()).or_default().push(node);
        }
        grouped
    }

    /// Fast pre-order traversal of all named nodes.
    pub fn all_named_nodes(&self) -> Vec<Node<'_>> {
        named_subtree(self.root())
    }

    #[inline]
    pub fn nodes(&self) -> Vec<Node<'_>> {
        self.all_named_nodes()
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
}

#[inline]
pub fn node_text<'a>(text: &'a str, node: Node<'_>) -> &'a str {
    text.get(node.byte_range()).unwrap_or("")
}

fn normalized_python_splat_bytes(bytes: &[u8]) -> Option<Vec<u8>> {
    // Work around a tree-sitter-python 0.25 grammar quirk where `*(expr)` inside an
    // unparenthesized tuple (e.g. `a, b = x, *(sorted(...))`) triggers syntax recovery.
    // Blanking the redundant outer `(` and `)` preserves every byte offset and line number.
    let mut out: Option<Vec<u8>> = None;
    let mut i = 0usize;
    while i + 2 < bytes.len() {
        if bytes[i] == b'*' && bytes[i + 1] == b'(' && (i == 0 || bytes[i - 1] != b'*') {
            let mut j = i;
            while j > 0 && matches!(bytes[j - 1], b' ' | b'\t') {
                j -= 1;
            }
            if j > 0 && matches!(bytes[j - 1], b',' | b'=' | b'(' | b'[' | b'{') {
                let mut depth = 0usize;
                let mut k = i + 1;
                let mut quote: Option<u8> = None;
                let mut close_pos = None;
                while k < bytes.len() {
                    let b = bytes[k];
                    if let Some(q) = quote {
                        if b == b'\\' {
                            k += 2;
                            continue;
                        }
                        if b == q {
                            quote = None;
                        }
                    } else if b == b'\'' || b == b'"' {
                        quote = Some(b);
                    } else if b == b'(' {
                        depth += 1;
                    } else if b == b')' {
                        depth -= 1;
                        if depth == 0 {
                            close_pos = Some(k);
                            break;
                        }
                    } else if b == b'\n' {
                        break;
                    }
                    k += 1;
                }
                if let Some(close) = close_pos {
                    let inner = &bytes[i + 2..close];
                    // Only unwrap single-expression parens (not tuple literals with top-level commas)
                    let mut inner_depth = 0usize;
                    let mut has_top_comma = false;
                    for &b in inner {
                        match b {
                            b'(' | b'[' | b'{' => inner_depth += 1,
                            b')' | b']' | b'}' => inner_depth = inner_depth.saturating_sub(1),
                            b',' if inner_depth == 0 => {
                                has_top_comma = true;
                                break;
                            }
                            _ => {}
                        }
                    }
                    if !has_top_comma && !inner.is_empty() {
                        let buf = out.get_or_insert_with(|| bytes.to_vec());
                        buf[i + 1] = b' ';
                        buf[close] = b' ';
                    }
                }
            }
        }
        i += 1;
    }
    out
}

fn compute_line_starts(bytes: &[u8]) -> Vec<usize> {
    if bytes.is_empty() {
        return Vec::new();
    }
    let mut starts = Vec::with_capacity(bytes.len() / 32 + 1);
    starts.push(0);
    for pos in memchr::memchr_iter(b'\n', bytes) {
        if pos + 1 < bytes.len() {
            starts.push(pos + 1);
        }
    }
    starts
}

#[inline]
fn resolve_node_ref<'a>(root: Node<'a>, r: NodeRef) -> Option<Node<'a>> {
    let mut cur = root.named_descendant_for_byte_range(r.start as usize, r.end as usize)?;
    loop {
        if cur.id() == r.id {
            return Some(cur);
        }
        cur = cur.parent()?;
    }
}

fn walk_named_index(
    cursor: &mut tree_sitter::TreeCursor<'_>,
    counts: &mut [usize],
    refs: &mut [Vec<NodeRef>],
) -> usize {
    let mut preorder = 0u32;
    loop {
        let node = cursor.node();
        if node.is_named() {
            let id = node.kind_id() as usize;
            if let Some(slot) = counts.get_mut(id) {
                *slot += 1;
                refs[id].push(NodeRef {
                    start: node.start_byte() as u32,
                    end: node.end_byte() as u32,
                    id: node.id(),
                    preorder,
                });
            }
            preorder += 1;
        }
        if cursor.goto_first_child() {
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return preorder as usize;
            }
        }
    }
}

fn collect_matching_ids<'a>(cursor: &mut tree_sitter::TreeCursor<'a>, ids: &[u16], out: &mut Vec<Node<'a>>) {
    loop {
        let node = cursor.node();
        if node.is_named() && ids.contains(&node.kind_id()) {
            out.push(node);
        }
        if cursor.goto_first_child() {
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return;
            }
        }
    }
}

fn collect_all_named<'a>(cursor: &mut tree_sitter::TreeCursor<'a>, out: &mut Vec<Node<'a>>) {
    loop {
        let node = cursor.node();
        if node.is_named() {
            out.push(node);
        }
        if cursor.goto_first_child() {
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return;
            }
        }
    }
}

pub(crate) fn named_subtree<'a>(node: Node<'a>) -> Vec<Node<'a>> {
    let mut out = Vec::new();
    let mut cursor = node.walk();
    collect_all_named(&mut cursor, &mut out);
    out
}

pub(crate) fn named_children<'a>(node: Node<'a>) -> Vec<Node<'a>> {
    let mut cursor = node.walk();
    node.named_children(&mut cursor).collect()
}

pub(crate) fn children_by_field<'a>(node: Node<'a>, field: &str) -> Vec<Node<'a>> {
    (0..node.child_count())
        .filter(|&index| node.field_name_for_child(index) == Some(field))
        .filter_map(|index| node.child(index))
        .collect()
}

#[inline]
pub fn line_of(node: Node<'_>) -> usize {
    node.start_position().row + 1
}
