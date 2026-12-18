use std::collections::VecDeque;

use memchr::memmem;
use tree_sitter::{Node, Tree};

mod model;
mod statements;
mod text;

pub use model::{
    DYNAMIC_IMPORT_FUNCTIONS, PythonImport, WILDCARD, enter_import_cache, exit_import_cache, seed_import_cache,
};
pub use text::{fold_identifiers, parse_python_ast};

use crate::syntax::node_text;
use model::{Grammar, cached_imports, grammar, store_imports};
use statements::{extract_statement_imports, record_statement};
use text::unescape_python_string;

#[derive(Clone, Copy, PartialEq, Eq)]
enum ImportGate {
    None,
    Statements,
    Dynamic,
}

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
    let folded = fold_identifiers(text);
    classify_imports(folded.as_bytes())
}

pub fn may_import_dynamically(text: &str) -> bool {
    import_gate(text) == ImportGate::Dynamic
}

pub fn may_have_imports(text: &str) -> bool {
    import_gate(text) != ImportGate::None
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

fn string_content(raw: &str) -> Option<&str> {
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
    Some(&rest[delimiter..rest.len() - delimiter])
}

fn string_literal_value(text: &str, node: Node<'_>) -> Option<String> {
    let grammar = grammar();
    if node.kind_id() != grammar.string {
        return None;
    }
    let interpolated = (0..node.named_child_count() as u32)
        .filter_map(|index| node.named_child(index))
        .any(|child| child.kind_id() == grammar.interpolation);
    if interpolated {
        return None;
    }
    let content = string_content(node_text(text, node))?;
    Some(unescape_python_string(content))
}

fn first_positional<'a>(arguments: Node<'a>, grammar: &Grammar) -> Option<Node<'a>> {
    (0..arguments.named_child_count() as u32)
        .filter_map(|index| arguments.named_child(index))
        .find(|child| child.kind_id() != grammar.keyword_argument)
}

fn literal_module_argument(text: &str, call: Node<'_>) -> Option<String> {
    let grammar = grammar();
    let arguments = call.child_by_field_id(grammar.arguments_field)?;
    let module = string_literal_value(text, first_positional(arguments, grammar)?)?;
    (!module.is_empty() && !module.starts_with('.')).then_some(module)
}

fn dynamic_import(text: &str, node: Node<'_>, grammar: &Grammar) -> Option<PythonImport> {
    if node.kind_id() != grammar.call {
        return None;
    }
    let name = called_name(text, node)?;
    if !DYNAMIC_IMPORT_FUNCTIONS.contains(&name.as_str()) {
        return None;
    }
    let module = literal_module_argument(text, node)?;
    Some(PythonImport::bare(node.start_position().row + 1, 0, module))
}

fn record_node(text: &str, node: Node<'_>, grammar: &Grammar, found: &mut Vec<PythonImport>) -> bool {
    if record_statement(text, node, grammar, found) {
        return true;
    }
    if let Some(import) = dynamic_import(text, node, grammar) {
        found.push(import);
    }
    false
}

fn extract_dynamic_imports(text: &str, root: Node<'_>) -> Vec<PythonImport> {
    let grammar = grammar();
    let mut found = Vec::new();
    let mut todo: VecDeque<Node<'_>> = VecDeque::new();
    todo.push_back(root);
    while let Some(node) = todo.pop_front() {
        if record_node(text, node, grammar, &mut found) {
            continue;
        }
        let mut cursor = node.walk();
        todo.extend(node.named_children(&mut cursor));
    }
    found
}

fn extract_imports(gate: ImportGate, text: &str, root: Node<'_>) -> Vec<PythonImport> {
    if gate == ImportGate::Dynamic {
        extract_dynamic_imports(text, root)
    } else {
        extract_statement_imports(text, root)
    }
}

pub fn python_imports_with_tree(text: &str, tree: &Tree) -> Vec<PythonImport> {
    let gate = import_gate(text);
    if gate == ImportGate::None {
        return Vec::new();
    }
    if let Some(cached) = cached_imports(text) {
        return (*cached).clone();
    }
    if tree.root_node().has_error() && text.contains("lazy") {
        return python_imports(text);
    }
    store_imports(text, extract_imports(gate, text, tree.root_node()))
}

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
