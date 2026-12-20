use rustc_hash::FxHashSet;
use tree_sitter::Node;

use super::shared::{TRIVIAL_LITERALS, collect_nodes_of, expand_bindings, has_open_word, matching_calls, path_finding};
use crate::reports::findings::Finding;
use crate::syntax::python_calls::{import_bindings_ref, keyword_values, positional_arguments};
use crate::syntax::python_strings::is_constant_string;
use crate::syntax::{ParsedFile, named_children};

const PYTHON_PATH_CALLS: &[&str] = &["pathlib.Path", "os.path.join", "os.path.abspath", "os.path.expanduser"];
const PY_IMPORT_MODS: &[&str] = &["pathlib", "os", "os.path", "builtins"];

fn hardcoded_path_arg(argument: Node<'_>, parsed: &ParsedFile) -> bool {
    (argument.kind() == "identifier" && parsed.node_text(argument) == "__file__")
        || py_str(parsed, argument).is_some_and(|value| !TRIVIAL_LITERALS.contains(&value.as_str()))
}

fn hardcoded_open_arg(arguments: &[Node<'_>], parsed: &ParsedFile) -> bool {
    let positional = positional_arguments(arguments);
    let target = positional
        .first()
        .copied()
        .or_else(|| keyword_values(&parsed.text, arguments).get("file").copied());
    target.is_some_and(|target| py_str(parsed, target).is_some_and(|value| !TRIVIAL_LITERALS.contains(&value.as_str())))
}

fn import_matches(statement: Node<'_>, parsed: &ParsedFile) -> bool {
    if statement.kind() == "import_from_statement" {
        return statement
            .child_by_field_name("module_name")
            .is_some_and(|module| PY_IMPORT_MODS.contains(&parsed.node_text(module)));
    }
    parsed.child_nodes_by_field(statement, "name").into_iter().any(|name| {
        let text = parsed.node_text(name);
        let head = text.split('.').next().unwrap_or("").split(' ').next().unwrap_or("");
        PY_IMPORT_MODS.contains(&head)
    })
}

fn hardcoded_py_args(arguments: &[Node<'_>], parsed: &ParsedFile, is_path: bool) -> bool {
    if is_path {
        positional_arguments(arguments)
            .into_iter()
            .any(|argument| hardcoded_path_arg(argument, parsed))
    } else {
        hardcoded_open_arg(arguments, parsed)
    }
}

fn has_py_path_import(parsed: &ParsedFile) -> bool {
    let text = &parsed.text;
    if !text.contains("import") || !(text.contains("pathlib") || text.contains("os") || text.contains("builtins")) {
        return false;
    }
    collect_nodes_of(parsed, &["import_from_statement", "import_statement"])
        .into_iter()
        .any(|statement| import_matches(statement, parsed))
}

fn python_targets(parsed: &ParsedFile) -> (FxHashSet<String>, FxHashSet<String>) {
    let mut path_targets = FxHashSet::default();
    let mut open_targets = FxHashSet::default();
    if has_py_path_import(parsed) {
        let bindings = import_bindings_ref(parsed);
        path_targets = expand_bindings(bindings, PYTHON_PATH_CALLS, &["pathlib", "os", "os.path"]);
        open_targets = expand_bindings(bindings, &["builtins.open"], &["builtins"]);
    }
    if parsed.text.contains("open") && (parsed.text.contains("open(") || has_open_word(&parsed.text)) {
        open_targets.extend(["open".to_string(), "builtins.open".to_string()]);
    }
    (path_targets, open_targets)
}

pub(super) fn python_findings(parsed: &ParsedFile) -> Vec<Finding> {
    let (path_targets, open_targets) = python_targets(parsed);
    let targets: FxHashSet<String> = path_targets.union(&open_targets).cloned().collect();
    if targets.is_empty() {
        return Vec::new();
    }
    matching_calls(parsed, collect_nodes_of(parsed, &["call"]), &targets)
        .into_iter()
        .filter(|(_, callee, arguments)| hardcoded_py_args(arguments, parsed, path_targets.contains(callee)))
        .map(|(node, callee, _)| path_finding(parsed, node, &callee))
        .collect()
}

fn hex_escape(chars: &[char], index: &mut usize, escaped: char) -> Option<String> {
    let count = match escaped {
        'x' => 2,
        'u' => 4,
        _ => 8,
    };
    if *index + count > chars.len() {
        return None;
    }
    let digits: String = chars[*index..*index + count].iter().collect();
    let value = u32::from_str_radix(&digits, 16).ok()?;
    *index += count;
    Some(char::from_u32(value)?.to_string())
}

fn octal_escape(chars: &[char], index: &mut usize, escaped: char) -> Option<String> {
    let mut value = escaped.to_digit(8)?;
    let mut count = 1;
    while count < 3
        && let Some(next) = chars.get(*index)
        && let Some(digit) = next.to_digit(8)
    {
        value = value * 8 + digit;
        *index += 1;
        count += 1;
    }
    Some(char::from_u32(value)?.to_string())
}

fn decode_escape(chars: &[char], index: &mut usize) -> Option<String> {
    let escaped = *chars.get(*index)?;
    *index += 1;
    let simple = match escaped {
        '\n' => "",
        'n' => "\n",
        't' => "\t",
        'r' => "\r",
        'a' => "\x07",
        'b' => "\x08",
        'f' => "\x0c",
        'v' => "\x0b",
        '\\' => "\\",
        '\'' => "'",
        '"' => "\"",
        'x' | 'u' | 'U' => return hex_escape(chars, index, escaped),
        '0'..='7' => return octal_escape(chars, index, escaped),
        other => return Some(format!("\\{other}")),
    };
    Some(simple.to_string())
}

fn decode_escapes(content: &str) -> Option<String> {
    if !content.contains('\\') {
        return Some(content.to_string());
    }
    let chars: Vec<char> = content.chars().collect();
    let mut output = String::with_capacity(content.len());
    let mut index = 0;
    while index < chars.len() {
        if chars[index] != '\\' {
            output.push(chars[index]);
            index += 1;
            continue;
        }
        index += 1;
        if index == chars.len() {
            output.push('\\');
            break;
        }
        output.push_str(&decode_escape(&chars, &mut index)?);
    }
    Some(output)
}

fn string_parts<'a>(parsed: &'a ParsedFile, node: Node<'_>) -> Option<(&'a str, bool)> {
    if node.kind() != "string" {
        return None;
    }
    let raw = parsed.node_text(node);
    let quote_index = raw.find(['\'', '"'])?;
    let prefix = &raw[..quote_index];
    if prefix.bytes().any(|byte| matches!(byte, b'b' | b'B' | b'f' | b'F')) {
        return None;
    }
    let quote = raw.as_bytes()[quote_index];
    let rest = &raw[quote_index..];
    let triple = rest.len() >= 3 && rest.as_bytes()[1] == quote && rest.as_bytes()[2] == quote;
    let delimiter = if triple { 3 } else { 1 };
    if rest.len() < delimiter * 2
        || !rest.as_bytes()[rest.len() - delimiter..]
            .iter()
            .all(|byte| *byte == quote)
    {
        return None;
    }
    let raw_prefix = prefix.bytes().any(|byte| matches!(byte, b'r' | b'R'));
    Some((&rest[delimiter..rest.len() - delimiter], raw_prefix))
}

fn py_str(parsed: &ParsedFile, node: Node<'_>) -> Option<String> {
    if !is_constant_string(node) {
        return None;
    }
    if node.kind() == "concatenated_string" {
        let mut value = String::new();
        for child in named_children(node) {
            value.push_str(&py_str(parsed, child)?);
        }
        return Some(value);
    }
    let (content, raw) = string_parts(parsed, node)?;
    raw.then(|| content.to_string()).or_else(|| decode_escapes(content))
}
