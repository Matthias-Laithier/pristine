//! Python import statement extraction, implemented directly on the tree-sitter
//! syntax tree instead of `ast.parse`.
//!
//! The walkers are iterative and preserve the Python implementation's ordering:
//! statement-only extraction visits nested containers depth-first from the end
//! of each statement list, while dynamic extraction is breadth-first.

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::OnceLock;

use memchr::memmem;
use rustc_hash::FxHashMap;
use tree_sitter::{Node, Tree};

use crate::syntax::{Language, parse_tree};

pub const DYNAMIC_IMPORT_FUNCTIONS: &[&str] = &["import_module", "__import__"];
pub const WILDCARD: &str = "*";

/// Python node kinds and field ids the walkers dispatch on, resolved once from
/// the grammar so the hot loops compare `u16` ids instead of names.
struct Grammar {
    import_statement: u16,
    import_from_statement: u16,
    future_import_statement: u16,
    wildcard_import: u16,
    aliased_import: u16,
    dotted_name: u16,
    call: u16,
    attribute: u16,
    identifier: u16,
    keyword_argument: u16,
    string: u16,
    interpolation: u16,
    block: u16,
    decorated_definition: u16,
    function_definition: u16,
    class_definition: u16,
    with_statement: u16,
    except_clause: u16,
    case_clause: u16,
    if_statement: u16,
    elif_clause: u16,
    for_statement: u16,
    while_statement: u16,
    else_clause: u16,
    try_statement: u16,
    finally_clause: u16,
    match_statement: u16,
    body_field: u16,
    definition_field: u16,
    consequence_field: u16,
    alternative_field: u16,
    module_name_field: u16,
    name_field: u16,
    attribute_field: u16,
    function_field: u16,
    arguments_field: u16,
}

fn grammar() -> &'static Grammar {
    static GRAMMAR: OnceLock<Grammar> = OnceLock::new();
    GRAMMAR.get_or_init(|| {
        let language = Language::Python.ts_language();
        let kind = |name: &str| language.id_for_node_kind(name, true);
        let field = |name: &str| language.field_id_for_name(name).map_or(0, |id| id.get());
        Grammar {
            import_statement: kind("import_statement"),
            import_from_statement: kind("import_from_statement"),
            future_import_statement: kind("future_import_statement"),
            wildcard_import: kind("wildcard_import"),
            aliased_import: kind("aliased_import"),
            dotted_name: kind("dotted_name"),
            call: kind("call"),
            attribute: kind("attribute"),
            identifier: kind("identifier"),
            keyword_argument: kind("keyword_argument"),
            string: kind("string"),
            interpolation: kind("interpolation"),
            block: kind("block"),
            decorated_definition: kind("decorated_definition"),
            function_definition: kind("function_definition"),
            class_definition: kind("class_definition"),
            with_statement: kind("with_statement"),
            except_clause: kind("except_clause"),
            case_clause: kind("case_clause"),
            if_statement: kind("if_statement"),
            elif_clause: kind("elif_clause"),
            for_statement: kind("for_statement"),
            while_statement: kind("while_statement"),
            else_clause: kind("else_clause"),
            try_statement: kind("try_statement"),
            finally_clause: kind("finally_clause"),
            match_statement: kind("match_statement"),
            body_field: field("body"),
            definition_field: field("definition"),
            consequence_field: field("consequence"),
            alternative_field: field("alternative"),
            module_name_field: field("module_name"),
            name_field: field("name"),
            attribute_field: field("attribute"),
            function_field: field("function"),
            arguments_field: field("arguments"),
        }
    })
}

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

/// Cache the imports and hand them back, so callers never clone the result
/// while the cache is inactive.
fn store_imports(text: &str, imports: Vec<PythonImport>) -> Vec<PythonImport> {
    IMPORT_CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        if cache.active > 0 {
            cache.entries.insert(text.to_string(), Rc::new(imports.clone()));
        }
        imports
    })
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

/// Fold the compatibility characters Python's NFKC identifier normalization
/// turns into ASCII. Fullwidth ASCII forms (`\u{FF01}` through `\u{FF5E}`) and
/// the ideographic space are the compatibility spellings that can hide ASCII
/// keywords and callee names behind non-ASCII bytes, so folding them keeps
/// prefilters and callee matching aligned with `ast.parse`.
pub fn fold_identifiers(text: &str) -> Cow<'_, str> {
    if text.is_ascii() || !has_compatibility_spelling(text.as_bytes()) {
        return Cow::Borrowed(text);
    }
    let mut folded: Option<String> = None;
    let mut last = 0;
    for (index, ch) in text.char_indices() {
        let Some(replacement) = fold_compatibility(ch) else {
            continue;
        };
        let buffer = folded.get_or_insert_with(|| String::with_capacity(text.len()));
        buffer.push_str(&text[last..index]);
        buffer.push(replacement);
        last = index + ch.len_utf8();
    }
    match folded {
        Some(mut buffer) => {
            buffer.push_str(&text[last..]);
            Cow::Owned(buffer)
        }
        None => Cow::Borrowed(text),
    }
}

/// Whether the bytes contain a character [`fold_compatibility`] can rewrite.
/// Fullwidth forms start with `EF BC` or `EF BD` and the ideographic space with
/// `E3 80 80`, so accented or punctuation-heavy text skips the character loop.
fn has_compatibility_spelling(bytes: &[u8]) -> bool {
    memmem::find(bytes, &[0xEF, 0xBC]).is_some()
        || memmem::find(bytes, &[0xEF, 0xBD]).is_some()
        || memmem::find(bytes, b"\xE3\x80\x80").is_some()
}

fn fold_compatibility(ch: char) -> Option<char> {
    match ch {
        '\u{FF01}'..='\u{FF5E}' => char::from_u32(ch as u32 - 0xFEE0),
        '\u{3000}' => Some(' '),
        _ => None,
    }
}

fn called_name(text: &str, call: Node<'_>) -> Option<String> {
    let grammar = grammar();
    let function = call.child_by_field_id(grammar.function_field)?;
    if function.kind_id() == grammar.attribute {
        function
            .child_by_field_id(grammar.attribute_field)
            .map(|node| fold_identifiers(node_text(text, node)).into_owned())
    } else if function.kind_id() == grammar.identifier {
        Some(fold_identifiers(node_text(text, function)).into_owned())
    } else {
        None
    }
}

fn string_literal_value(text: &str, node: Node<'_>) -> Option<String> {
    let grammar = grammar();
    if node.kind_id() != grammar.string {
        return None;
    }
    for index in 0..node.named_child_count() as u32 {
        let Some(child) = node.named_child(index) else {
            continue;
        };
        if child.kind_id() == grammar.interpolation {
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
    let grammar = grammar();
    let arguments = call.child_by_field_id(grammar.arguments_field)?;
    let mut first = None;
    for index in 0..arguments.named_child_count() as u32 {
        let Some(child) = arguments.named_child(index) else {
            continue;
        };
        if child.kind_id() != grammar.keyword_argument {
            first = Some(child);
            break;
        }
    }
    let module = string_literal_value(text, first?)?;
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
    let grammar = grammar();
    if node.kind_id() == grammar.aliased_import {
        node.child_by_field_id(grammar.name_field)
            .map(|name| node_text(text, name))
            .unwrap_or("")
    } else {
        node_text(text, node)
    }
}

/// One indexed pass collects the imported names: every named child that is not
/// the module, a wildcard or an extra (`line_continuation`, `comment`) is a
/// `dotted_name` or an `aliased_import` name.
fn from_import(text: &str, node: Node<'_>) -> PythonImport {
    let grammar = grammar();
    let module_node = node.child_by_field_id(grammar.module_name_field);
    let (level, module) = module_node
        .map(|module| split_relative_module(node_text(text, module)))
        .unwrap_or((0, ""));
    let module = fold_identifiers(module).into_owned();
    let mut aliases: Vec<String> = Vec::new();
    let mut wildcard = false;
    for index in 0..node.named_child_count() as u32 {
        let Some(child) = node.named_child(index) else {
            continue;
        };
        let id = child.kind_id();
        if id == grammar.wildcard_import {
            wildcard = true;
        } else if (id == grammar.dotted_name || id == grammar.aliased_import)
            && module_node.is_none_or(|module| module.id() != child.id())
        {
            aliases.push(fold_identifiers(import_alias_name(text, child)).into_owned());
        }
    }
    if wildcard && !aliases.is_empty() {
        aliases.push(WILDCARD.to_string());
    }
    let names: Vec<String> = if wildcard && aliases.is_empty() {
        Vec::new()
    } else if aliases.len() == 1 {
        let first = aliases.remove(0);
        if first == WILDCARD { Vec::new() } else { vec![first] }
    } else {
        aliases.into_iter().filter(|name| name != WILDCARD).collect()
    };
    PythonImport {
        line: node.start_position().row + 1,
        level,
        module,
        names,
    }
}

fn future_from_import(text: &str, node: Node<'_>) -> PythonImport {
    let mut statement = from_import(text, node);
    statement.level = 0;
    statement.module = String::from("__future__");
    statement
}

/// The imported `name` nodes in source order, skipping extras such as
/// continuation lines and comments.
fn import_names<'a>(node: Node<'a>, grammar: &Grammar) -> impl Iterator<Item = Node<'a>> {
    (0..node.named_child_count() as u32)
        .filter_map(move |index| node.named_child(index))
        .filter(move |child| {
            let id = child.kind_id();
            id == grammar.dotted_name || id == grammar.aliased_import
        })
}

fn push_plain_imports(text: &str, node: Node<'_>, found: &mut Vec<PythonImport>) {
    let line = node.start_position().row + 1;
    for name in import_names(node, grammar()) {
        found.push(PythonImport {
            line,
            level: 0,
            module: fold_identifiers(import_alias_name(text, name)).into_owned(),
            names: Vec::new(),
        });
    }
}

/// Append a statement list without materializing an intermediate `Vec`.
fn push_statement_list<'a>(pending: &mut Vec<Node<'a>>, statements: Node<'a>) {
    for index in 0..statements.named_child_count() as u32 {
        if let Some(child) = statements.named_child(index) {
            pending.push(child);
        }
    }
}

fn push_block<'a>(pending: &mut Vec<Node<'a>>, block: Option<Node<'a>>) {
    if let Some(block) = block {
        push_statement_list(pending, block);
    }
}

fn first_named_child<'a>(node: Node<'a>, kind_id: u16) -> Option<Node<'a>> {
    for index in 0..node.named_child_count() as u32 {
        let child = node.named_child(index)?;
        if child.kind_id() == kind_id {
            return Some(child);
        }
    }
    None
}

fn push_alternatives<'a>(pending: &mut Vec<Node<'a>>, node: Node<'a>, grammar: &Grammar) {
    // `if` / `for` / `while` take at most one alternative node.
    let Some(alternative) = node.child_by_field_id(grammar.alternative_field) else {
        return;
    };
    if alternative.kind_id() == grammar.else_clause {
        push_block(pending, alternative.child_by_field_id(grammar.body_field));
    } else {
        pending.push(alternative);
    }
}

/// Append the statements of a compound statement's bodies to `pending`.
///
/// Python `import` / `from ... import` statements are statements, so they can
/// only appear as direct children of a statement list. Descending into a
/// compound statement's bodies therefore visits every reachable import without
/// touching expressions, parameters or annotations.
fn push_nested<'a>(node: Node<'a>, pending: &mut Vec<Node<'a>>, grammar: &Grammar) {
    let id = node.kind_id();
    if id == grammar.decorated_definition {
        if let Some(definition) = node.child_by_field_id(grammar.definition_field) {
            pending.push(definition);
        }
    } else if id == grammar.function_definition || id == grammar.class_definition || id == grammar.with_statement {
        push_block(pending, node.child_by_field_id(grammar.body_field));
    } else if id == grammar.case_clause {
        push_block(pending, node.child_by_field_id(grammar.consequence_field));
    } else if id == grammar.except_clause {
        push_block(pending, first_named_child(node, grammar.block));
    } else if id == grammar.if_statement || id == grammar.elif_clause {
        push_block(pending, node.child_by_field_id(grammar.consequence_field));
        push_alternatives(pending, node, grammar);
    } else if id == grammar.for_statement || id == grammar.while_statement {
        push_block(pending, node.child_by_field_id(grammar.body_field));
        push_alternatives(pending, node, grammar);
    } else if id == grammar.try_statement {
        push_block(pending, node.child_by_field_id(grammar.body_field));
        let mut handlers = Vec::new();
        let mut else_block = None;
        let mut finally_block = None;
        for index in 0..node.named_child_count() as u32 {
            let Some(child) = node.named_child(index) else {
                continue;
            };
            let child_id = child.kind_id();
            if child_id == grammar.except_clause {
                handlers.push(child);
            } else if child_id == grammar.else_clause {
                else_block = child.child_by_field_id(grammar.body_field);
            } else if child_id == grammar.finally_clause {
                finally_block = first_named_child(child, grammar.block);
            }
        }
        push_block(pending, else_block);
        push_block(pending, finally_block);
        pending.extend(handlers);
    } else if id == grammar.match_statement {
        push_block(pending, node.child_by_field_id(grammar.body_field));
    }
}

fn extract_statement_imports(text: &str, root: Node<'_>) -> Vec<PythonImport> {
    let grammar = grammar();
    let mut found = Vec::new();
    let mut pending: Vec<Node<'_>> = Vec::with_capacity(16);
    push_statement_list(&mut pending, root);
    while let Some(node) = pending.pop() {
        let id = node.kind_id();
        if id == grammar.import_statement {
            push_plain_imports(text, node, &mut found);
        } else if id == grammar.import_from_statement {
            found.push(from_import(text, node));
        } else if id == grammar.future_import_statement {
            found.push(future_from_import(text, node));
        } else {
            push_nested(node, &mut pending, grammar);
        }
    }
    found
}

fn extract_dynamic_imports(text: &str, root: Node<'_>) -> Vec<PythonImport> {
    let grammar = grammar();
    let mut found = Vec::new();
    let mut todo: VecDeque<Node<'_>> = VecDeque::new();
    todo.push_back(root);
    while let Some(node) = todo.pop_front() {
        let id = node.kind_id();
        if id == grammar.import_from_statement {
            found.push(from_import(text, node));
            continue;
        }
        if id == grammar.future_import_statement {
            found.push(future_from_import(text, node));
            continue;
        }
        if id == grammar.import_statement {
            push_plain_imports(text, node, &mut found);
            continue;
        }
        if id == grammar.call
            && let Some(name) = called_name(text, node)
            && DYNAMIC_IMPORT_FUNCTIONS.contains(&name.as_str())
            && let Some(module) = literal_module_argument(text, node)
        {
            found.push(PythonImport {
                line: node.start_position().row + 1,
                level: 0,
                module,
                names: Vec::new(),
            });
        }
        for index in 0..node.named_child_count() as u32 {
            if let Some(child) = node.named_child(index) {
                todo.push_back(child);
            }
        }
    }
    found
}

/// What a single scan of the text's `import` spellings permits.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ImportGate {
    /// No statement or dynamic import can appear.
    None,
    /// Only statement-level imports can appear.
    Statements,
    /// A dynamic import callee may appear.
    Dynamic,
}

/// Classify a text in one pass over its `import` occurrences: every dynamic
/// callee spelling (`import_module`, `__import__`) contains the needle, so the
/// surrounding bytes decide whether it is one.
fn classify_imports(bytes: &[u8]) -> ImportGate {
    let mut gate = ImportGate::None;
    let mut start = 0;
    while let Some(offset) = memmem::find(&bytes[start..], b"import") {
        let index = start + offset;
        gate = ImportGate::Statements;
        let rest = &bytes[index + 6..];
        let dunder = rest.starts_with(b"__") && index >= 2 && &bytes[index - 2..index] == b"__";
        if rest.starts_with(b"_module") || dunder {
            return ImportGate::Dynamic;
        }
        start = index + 6;
    }
    gate
}

fn import_gate(text: &str) -> ImportGate {
    match fold_identifiers(text) {
        Cow::Owned(folded) => classify_imports(folded.as_bytes()),
        Cow::Borrowed(_) => classify_imports(text.as_bytes()),
    }
}

/// Whether the text may call a dynamic import function, either spelled in
/// ASCII or through NFKC-compatible identifier characters that Python folds to
/// ASCII before building its AST.
pub fn may_import_dynamically(text: &str) -> bool {
    import_gate(text) == ImportGate::Dynamic
}

pub fn may_have_imports(text: &str) -> bool {
    import_gate(text) != ImportGate::None
}

fn extract_imports(gate: ImportGate, text: &str, root: Node<'_>) -> Vec<PythonImport> {
    if gate == ImportGate::Dynamic {
        extract_dynamic_imports(text, root)
    } else {
        extract_statement_imports(text, root)
    }
}

/// Extract imports from an already parsed tree. The tree must have been produced
/// from the same text (or from [`parse_python_ast`], which preserves offsets).
pub fn python_imports_with_tree(text: &str, tree: &Tree) -> Vec<PythonImport> {
    let gate = import_gate(text);
    if gate == ImportGate::None {
        return Vec::new();
    }
    if let Some(cached) = cached_imports(text) {
        return (*cached).clone();
    }
    // An error-free tree already reflects the text: callers blank the Python
    // 3.15 `lazy` keyword before parsing (`ParsedFile::parse`, `parse_python_ast`),
    // so only error recovery around `lazy` needs an offset-preserving re-parse.
    if tree.root_node().has_error() && text.contains("lazy") {
        return python_imports(text);
    }
    store_imports(text, extract_imports(gate, text, tree.root_node()))
}

/// Extract all import statements and dynamic literal imports.
pub fn python_imports(text: &str) -> Vec<PythonImport> {
    let gate = import_gate(text);
    if gate == ImportGate::None {
        return Vec::new();
    }
    if let Some(cached) = cached_imports(text) {
        return (*cached).clone();
    }
    let Some(tree) = parse_python_ast(text) else {
        return store_imports(text, Vec::new());
    };
    store_imports(text, extract_imports(gate, text, tree.root_node()))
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
    fn comments_inside_parenthesized_imports_are_ignored() {
        let found = imports("from pkg import (\n    one,  # first\n    two,\n)\n");
        assert_eq!(found, vec![PythonImport::new(1, 0, "pkg", ["one", "two"])]);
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
    fn dynamic_imports_use_the_first_positional_argument() {
        // Only positional arguments count, matching `ast.Call.args[0]`.
        assert_eq!(imports("m = __import__('pkg', globals())\n"), vec![imp(1, 0, "pkg")]);
        assert_eq!(imports("m = __import__(chosen, 'ignored')\n"), Vec::new());
        assert_eq!(imports("m = __import__(name='pkg')\n"), Vec::new());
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
    fn fullwidth_identifiers_fold_to_ascii() {
        assert_eq!(fold_identifiers("\u{ff49}mport_module").as_ref(), "import_module");
        assert_eq!(fold_identifiers("__\u{ff49}mport__").as_ref(), "__import__");
        assert_eq!(fold_identifiers("plain").as_ref(), "plain");
        assert_eq!(fold_identifiers("caf\u{e9}").as_ref(), "caf\u{e9}");
    }

    #[test]
    fn compatibility_spelled_dynamic_imports_are_extracted() {
        let source =
            "import importlib\nimport invoices\n\n\ndef load():\n    \u{ff49}mportlib.\u{ff49}mport_module('taxes')\n";
        assert!(may_import_dynamically(source));
        assert!(imports(source).contains(&imp(6, 0, "taxes")));
    }

    #[test]
    fn compatibility_spelled_dynamic_imports_pass_the_import_gate() {
        let source = "x = \u{ff49}mportlib.\u{ff49}mport_module('taxes')\n";
        assert!(!source.contains("import"));
        assert!(may_have_imports(source));
        assert_eq!(imports(source), vec![imp(1, 0, "taxes")]);
        assert_eq!(imports("\u{ff49}mport_module('plain')\n"), vec![imp(1, 0, "plain")]);
    }

    #[test]
    fn compatibility_spelled_statement_identifiers_are_folded() {
        let found = imports("from \u{ff50}\u{ff4b}\u{ff47} import \u{ff54}\u{ff48}\u{ff49}\u{ff4e}\u{ff47}\n");
        assert_eq!(found, vec![PythonImport::new(1, 0, "pkg", ["thing"])]);
        assert_eq!(imports("import \u{ff4f}\u{ff53}\n"), vec![imp(1, 0, "os")]);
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
    fn lazy_source_with_error_recovery_tree_is_reparsed() {
        let source = "lazy import heavy\n";
        let raw = parse_tree(Language::Python, source.as_bytes()).expect("tree");
        assert!(raw.root_node().has_error());
        assert_eq!(python_imports_with_tree(source, &raw), vec![imp(1, 0, "heavy")]);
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
