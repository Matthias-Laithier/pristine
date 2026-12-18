use std::sync::LazyLock;

use memchr::memchr_iter;
use regex::{Captures, Regex};
use rustc_hash::FxHashSet;
use tree_sitter::Node;

use crate::syntax::parsing::is_docstring;
use crate::syntax::{DOCUMENTATION_PREFIXES, ParsedFile, line_of, named_children};

pub(super) const CHECK_ID: &str = "STR-4";
pub(super) const PREVIEW_LENGTH: usize = 60;
pub(super) const PREVIEW_WORD_LIMIT: usize = PREVIEW_LENGTH / 2 + 1;
pub(super) const SCRIPT_METADATA_MARKER: &str = "# /// ";
pub(super) const CHECKED_JAVASCRIPT_SUFFIXES: &[&str] = &[".js", ".mjs", ".cjs"];

const SCRIPT_METADATA_PATTERN: &str = r"(?m)^# /// (?P<type>[a-zA-Z0-9-]+)$\s(?P<content>(^#(| .*)$\s)+)^# ///$";
const NOQA_CODE: &str = r"(?:[A-Z]{1,6}\d+[A-Z0-9]*|ALL)";
const TYPE: &str = r"\{.+\}";
const NAME: &str = r"\[?[\w$.]+(=[^\]]*)?\]?";

pub(super) static SCRIPT_METADATA: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(SCRIPT_METADATA_PATTERN).ok());
pub(super) static JSDOC_DECORATION: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^\s*(/\*\*|\*/|\*)?|\*/\s*$").ok());
pub(super) static TYPE_TAG: LazyLock<Option<Regex>> = LazyLock::new(|| {
    let pattern = format!(
        concat!(
            r"^(?:@(type|satisfies)\s*{TYPE}|@(param|property)\s*{TYPE}\s*{NAME}|",
            r"@returns?\s*{TYPE}|@typedef\s*({TYPE}\s*)?[\w$]+|",
            r"@template\s+({TYPE}\s+)?[\w$]+(\s*,\s*[\w$]+)*)$"
        ),
        TYPE = TYPE,
        NAME = NAME
    );
    Regex::new(&pattern).ok()
});
pub(super) static DIRECTIVE_COMMENT_PATTERN: LazyLock<Option<Regex>> = LazyLock::new(|| {
    let pattern = format!(
        concat!(
            r"^\s*(?:#+|//+!?|/\*+!?|--+|;+|%+)?\s*(?:",
            r"noqa(?:\s*:\s*{NOQA_CODE}(?:\s*,\s*{NOQA_CODE})*)?\s*$|",
            r"type:\s*(?:ignore(?:\[[A-Za-z0-9_.,\s-]+\])?\s*$|[\w\[\],|\s.]+$)|",
            r"fmt:\s*(off|on|skip)\s*$|pragma:\s*no\s+cover\s*$|(-\*-\s*)?(en)?coding[:=]|",
            r"(pyright|mypy|ty|pyrefly|pylint|ruff|flake8|isort|jshint|jscs)\s*:|",
            r"(eslint|stylelint|oxlint)-(disable|enable)|@ts-(ignore|expect-error|nocheck|check)\b|",
            r"(prettier|biome|deno-lint|dprint)-ignore|(istanbul|c8|v8)\s+ignore\b|<reference\s|",
            r"@(jsx|jsxImportSource|vitest-environment|jest-environment)\b|SPDX-License-Identifier:)"
        ),
        NOQA_CODE = NOQA_CODE
    );
    Regex::new(&format!("(?i){pattern}")).ok()
});

fn is_script_block(captures: &Captures<'_>, line: usize, newlines: usize, comment_lines: &FxHashSet<usize>) -> bool {
    captures.name("type").map(|found| found.as_str()) == Some("script")
        && (line..=line + newlines).all(|candidate| comment_lines.contains(&candidate))
}

pub(super) fn script_metadata_lines(parsed: &ParsedFile, comment_lines: &FxHashSet<usize>) -> FxHashSet<usize> {
    let Some(regex) = SCRIPT_METADATA.as_ref() else {
        return FxHashSet::default();
    };
    let normalized = parsed.text.replace("\r\n", "\n");
    let bytes = normalized.as_bytes();
    let mut exempt = FxHashSet::default();
    for captures in regex.captures_iter(&normalized) {
        let Some(whole) = captures.get(0) else {
            continue;
        };
        let line = 1 + memchr_iter(b'\n', &bytes[..whole.start()]).count();
        let newlines = memchr_iter(b'\n', &bytes[whole.start()..whole.end()]).count();
        if is_script_block(&captures, line, newlines, comment_lines) {
            exempt.extend(line..=line + newlines);
        }
    }
    exempt
}

pub(super) fn is_documentation(text: &str) -> bool {
    let candidate = text.trim_start_matches(|character| character <= ' ');
    DOCUMENTATION_PREFIXES.iter().any(|p| candidate.starts_with(p))
}

fn publishes_docstring(parsed: &ParsedFile, decorator: Node<'_>) -> bool {
    let expr = decorator.named_child(0);
    let target = expr.and_then(|node| node.child_by_field_name("function")).or(expr);
    let name = target.and_then(|node| node.child_by_field_name("attribute")).or(target);
    let Some(name) = name else {
        return false;
    };
    let decorator = parsed.node_text(name);
    let serves = matches!(
        decorator,
        "tool" | "tool_plain" | "function_tool" | "resource" | "prompt" | "command" | "group"
    );
    let routes = matches!(decorator, "get" | "post" | "put" | "patch" | "delete" | "api_route");
    let arguments = expr
        .filter(|node| node.kind() == "call")
        .and_then(|node| node.child_by_field_name("arguments"));
    (serves || routes) && arguments.is_none_or(|arguments| !mentions_description(parsed, arguments))
}

fn mentions_description(parsed: &ParsedFile, arguments: Node<'_>) -> bool {
    named_children(arguments).iter().any(|child| {
        child.kind() == "keyword_argument"
            && child
                .child_by_field_name("name")
                .is_some_and(|name| parsed.node_text(name) == "description")
    })
}

fn framework_docstring_line(parsed: &ParsedFile, decorated: Node<'_>) -> Option<usize> {
    let definition = decorated
        .child_by_field_name("definition")
        .filter(|node| node.kind() == "function_definition")?;
    let first = named_children(definition.child_by_field_name("body")?)
        .first()
        .copied()?;
    named_children(decorated)
        .into_iter()
        .any(|child| child.kind() == "decorator" && publishes_docstring(parsed, child))
        .then(|| line_of(first))
}

fn is_doc_read(parsed: &ParsedFile, node: Node<'_>) -> bool {
    if parsed.node_text(node) != "__doc__" {
        return false;
    }
    let Some(parent) = node.parent() else {
        return false;
    };
    let field = match parent.kind() {
        "attribute" => "attribute",
        "keyword_argument" => "name",
        "assignment" => "left",
        _ => return true,
    };
    parent.child_by_field_name(field).map(|found| found.id()) != Some(node.id())
}

fn docstring_of(container: Node<'_>) -> Option<Node<'_>> {
    let first = named_children(container).first().copied()?;
    let candidate = if first.kind() != "expression_statement" {
        first
    } else if first.named_child_count() == 1 {
        first.named_child(0)?
    } else {
        return None;
    };
    is_docstring(candidate).then_some(candidate)
}

pub(super) fn machine_read_docstring_lines(parsed: &ParsedFile) -> FxHashSet<usize> {
    let mut lines: FxHashSet<usize> = parsed
        .nodes_of(&["decorated_definition"])
        .into_iter()
        .filter_map(|node| framework_docstring_line(parsed, node))
        .collect();
    if let Some(first) = docstring_of(parsed.root())
        && parsed.text.contains("__doc__")
        && parsed
            .nodes_of(&["identifier"])
            .iter()
            .any(|node| is_doc_read(parsed, *node))
    {
        lines.insert(line_of(first));
    }
    lines
}

fn could_be_docstring(bytes: &[u8], position: usize) -> bool {
    matches!(
        bytes.get(position),
        Some(b'\'' | b'"' | b'r' | b'R' | b'b' | b'B' | b'f' | b'F' | b'u' | b'U')
    )
}

pub(super) fn python_docstrings(parsed: &ParsedFile) -> Vec<Node<'_>> {
    let is_ascii = parsed.is_ascii();
    let bytes = parsed.bytes();
    docstring_of(parsed.root())
        .into_iter()
        .chain(
            parsed
                .nodes_of(&["block"])
                .into_iter()
                .filter(|block| is_ascii || could_be_docstring(bytes, block.start_byte()))
                .filter_map(docstring_of),
        )
        .collect()
}
