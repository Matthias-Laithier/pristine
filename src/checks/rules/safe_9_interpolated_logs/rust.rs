use tree_sitter::Node;

use crate::checks::testing::suite_a::in_rust_test_context;
use crate::syntax::fields::{child_by_field_id, field_ids};
use crate::syntax::{Language, ParsedFile, kind_name, named_children};

const LOG_MACROS: &[&str] = &["trace", "debug", "info", "warn", "error"];
const IGNORED_TOKENS: &[&str] = &["(", ")", "[", "]", "{", "}", "line_comment", "block_comment"];

#[derive(Clone, Copy)]
enum LogFlavor {
    Log,
    Tracing,
}

pub(super) fn may_interpolate(parsed: &ParsedFile) -> bool {
    let text = &parsed.text;
    !parsed.is_test
        && (text.contains("log") || text.contains("tracing"))
        && (text.contains("format") || text.contains('+'))
        && LOG_MACROS.iter().any(|marker| text.contains(*marker))
}

pub(super) fn message_builder(parsed: &ParsedFile, node: Node<'_>) -> Option<&'static str> {
    let flavor = log_flavor(parsed, node)?;
    if in_rust_test_context(parsed, node) {
        return None;
    }
    let tokens = named_children(node)
        .into_iter()
        .find(|child| child.kind() == "token_tree")?;
    token_arguments(tokens)
        .iter()
        .find_map(|argument| argument_builder(parsed, flavor, argument))
}

fn compact(parsed: &ParsedFile, node: Node<'_>) -> String {
    parsed.node_text(node).split_whitespace().collect()
}

fn qualified_flavor(name: &str) -> Option<LogFlavor> {
    let (crate_name, macro_name) = name.trim_start_matches("::").split_once("::")?;
    let flavor = match crate_name {
        "log" => LogFlavor::Log,
        "tracing" => LogFlavor::Tracing,
        _ => return None,
    };
    LOG_MACROS.contains(&macro_name).then_some(flavor)
}

fn import_entry(entry: &str, macro_name: &str) -> bool {
    entry == "*"
        || entry == macro_name
        || entry.strip_prefix(macro_name).and_then(|rest| rest.strip_prefix("as")) == Some(macro_name)
}

fn clause_imports(clause: &str, crate_name: &str, macro_name: &str) -> bool {
    let Some(rest) = clause.strip_prefix(crate_name).and_then(|rest| rest.strip_prefix("::")) else {
        return false;
    };
    if import_entry(rest, macro_name) {
        return true;
    }
    let Some(list) = rest.strip_prefix('{').and_then(|rest| rest.strip_suffix('}')) else {
        return false;
    };
    list.split(',').any(|entry| import_entry(entry, macro_name))
}

fn imported_flavor(parsed: &ParsedFile, macro_name: &str) -> Option<LogFlavor> {
    if !LOG_MACROS.contains(&macro_name) {
        return None;
    }
    for declaration in parsed.nodes_of(&["use_declaration"]) {
        let Some(argument) = child_by_field_id(declaration, field_ids(Language::Rust).argument) else {
            continue;
        };
        let clause = compact(parsed, argument);
        if clause_imports(&clause, "log", macro_name) {
            return Some(LogFlavor::Log);
        }
        if clause_imports(&clause, "tracing", macro_name) {
            return Some(LogFlavor::Tracing);
        }
    }
    None
}

fn log_flavor(parsed: &ParsedFile, node: Node<'_>) -> Option<LogFlavor> {
    let name = compact(parsed, child_by_field_id(node, field_ids(Language::Rust).macro_field)?);
    qualified_flavor(&name).or_else(|| imported_flavor(parsed, &name))
}

fn token_arguments<'tree>(tokens: Node<'tree>) -> Vec<Vec<Node<'tree>>> {
    let mut arguments = Vec::new();
    let mut current = Vec::new();
    let mut cursor = tokens.walk();
    for child in tokens.children(&mut cursor) {
        let kind = kind_name(Language::Rust, child.kind_id());
        if kind == "," {
            arguments.push(current);
            current = Vec::new();
        } else if !IGNORED_TOKENS.contains(&kind) {
            current.push(child);
        }
    }
    arguments.push(current);
    arguments
}

fn format_argument(parsed: &ParsedFile, argument: &[Node<'_>]) -> bool {
    argument.windows(3).enumerate().any(|(index, window)| {
        let unqualified = index == 0 || argument[index - 1].kind() != "::";
        unqualified
            && window[0].kind() == "identifier"
            && parsed.node_text(window[0]) == "format"
            && window[1].kind() == "!"
            && window[2].kind() == "token_tree"
    })
}

fn string_kind(node: &Node<'_>) -> bool {
    matches!(node.kind(), "string_literal" | "raw_string_literal")
}

fn concatenation_at(argument: &[Node<'_>], index: usize) -> bool {
    let Some(left) = index.checked_sub(1).and_then(|index| argument.get(index)) else {
        return false;
    };
    let Some(right) = argument.get(index + 1) else {
        return false;
    };
    let left_string = string_kind(left);
    let right_string = string_kind(right);
    (left_string || right_string) && (!left_string || !right_string)
}

fn string_concatenation(argument: &[Node<'_>]) -> bool {
    argument
        .iter()
        .enumerate()
        .any(|(index, node)| node.kind() == "+" && concatenation_at(argument, index))
}

fn argument_builder(parsed: &ParsedFile, flavor: LogFlavor, argument: &[Node<'_>]) -> Option<&'static str> {
    if matches!(flavor, LogFlavor::Tracing) && argument.iter().any(|node| node.kind() == "=") {
        return None;
    }
    if format_argument(parsed, argument) {
        return Some("a format! macro");
    }
    string_concatenation(argument).then_some("string concatenation")
}
