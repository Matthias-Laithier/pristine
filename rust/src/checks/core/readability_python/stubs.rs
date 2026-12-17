use std::sync::LazyLock;

use regex::Regex;
use tree_sitter::Node;

use crate::checks::definitions::{CheckLanguages, FileCheck};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::calls::callee_of;
use crate::syntax::{Language, ParsedFile};

use super::{children, finding, is_ellipsis, sole_statement};

const EXEMPT_DUNDERS: &[&str] = &[
    "__enter__",
    "__exit__",
    "__aenter__",
    "__aexit__",
    "__del__",
    "__post_init__",
];
const EXEMPT_BASE_SUFFIXES: &[&str] = &[
    "Protocol",
    "ABC",
    "ABCMeta",
    "Exception",
    "Error",
    "Warning",
    "TypedDict",
    "Enum",
];
const SCRIPT_FN_KINDS: &[&str] = &[
    "function_declaration",
    "method_definition",
    "arrow_function",
    "function_expression",
];
const NOT_IMPL_MSG: &str = concat!(
    "unimplemented production stub 'raise NotImplementedError'; implement the behavior or mark the interface ",
    "as @abstractmethod / Protocol"
);
const EMPTY_STUB_MSG: &str =
    "placeholder stub body ('{}') in production function '{}'; implement it or remove the dead stub";
const PLACEHOLDER_RETURN_MSG: &str =
    "production function returns placeholder string {}; implement the real logic instead of shipping a stub";
const SCRIPT_THROW_MSG: &str =
    "unimplemented production stub throws '{}'; implement the behavior instead of shipping a placeholder";

static FIXTURE_PATH_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(?:^|[/_.-])(?:fixture|fixtures|fake|fakes|mock|mocks|test[_-]context|testing)(?:$|[/_.-])")
        .expect("valid fixture path regex")
});
static PLACEHOLDER_TEXT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^\s*(?:todo|fixme|tbd|placeholder|not implemented|unimplemented|stub)(?:[:!\s].*)?$")
        .expect("valid placeholder text regex")
});
static THROW_STUB_TEXT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:not implemented|unimplemented|todo|fixme|stub)\b").expect("valid throw stub regex")
});

fn strip_quotes(raw: &str) -> Option<&str> {
    let length = raw.chars().count();
    if length >= 6
        && raw.len() >= 6
        && (raw.starts_with("\"\"\"") && raw.ends_with("\"\"\"") || raw.starts_with("'''") && raw.ends_with("'''"))
    {
        return Some(&raw[3..raw.len() - 3]);
    }
    if length >= 2
        && raw.len() >= 2
        && raw.as_bytes().first() == raw.as_bytes().last()
        && matches!(raw.as_bytes().first(), Some(b'\'' | b'"' | b'`'))
    {
        return Some(&raw[1..raw.len() - 1]);
    }
    None
}

fn has_exempt_decorator(parsed: &ParsedFile, parent: Option<Node<'_>>) -> bool {
    let Some(parent) = parent else {
        return false;
    };
    if parent.kind() != "decorated_definition" {
        return false;
    }
    children(parent).into_iter().any(|child| {
        if child.kind() != "decorator" || child.named_child_count() == 0 {
            return false;
        }
        let Some(first) = child.named_child(0) else {
            return false;
        };
        let raw = parsed.node_text(first);
        let name = raw.split('(').next().unwrap_or(raw).rsplit('.').next().unwrap_or(raw);
        matches!(name, "abstractmethod" | "overload")
    })
}

fn has_exempt_base(parsed: &ParsedFile, class: Node<'_>) -> bool {
    let bases = class
        .child_by_field_name("superclasses")
        .map(|node| parsed.node_text(node))
        .unwrap_or("");
    EXEMPT_BASE_SUFFIXES.iter().any(|suffix| bases.contains(suffix))
}

fn enclosing_class_is_exempt(parsed: &ParsedFile, mut current: Option<Node<'_>>) -> bool {
    while let Some(node) = current {
        if node.kind() == "class_definition" {
            return has_exempt_base(parsed, node);
        }
        if node.kind() == "function_definition" {
            return false;
        }
        current = node.parent();
    }
    false
}

fn is_exempt_py_function(parsed: &ParsedFile, function: Node<'_>) -> bool {
    let name = function
        .child_by_field_name("name")
        .map(|node| parsed.node_text(node))
        .unwrap_or("");
    if EXEMPT_DUNDERS.contains(&name) || has_exempt_decorator(parsed, function.parent()) {
        return true;
    }
    let parent = function.parent();
    let start = if parent.is_some_and(|node| node.kind() == "decorated_definition") {
        parent.and_then(|node| node.parent())
    } else {
        parent
    };
    enclosing_class_is_exempt(parsed, start)
}

fn stub_kind_of_py_body<'a>(parsed: &ParsedFile, function: Node<'a>) -> Option<(&'static str, Node<'a>)> {
    let body = function.child_by_field_name("body")?;
    let only = sole_statement(body)?;
    if only.kind() == "pass_statement" {
        return Some(("pass", only));
    }
    if is_ellipsis(only) {
        return Some(("...", only));
    }
    if only.kind() == "raise_statement" && only.named_child_count() >= 1 {
        let exception = only.named_child(0)?;
        let name = if exception.kind() == "call" {
            callee_of(&parsed.text, exception)
        } else {
            parsed.node_text(exception).into()
        };
        if name.rsplit('.').next() == Some("NotImplementedError") {
            return Some(("NotImplementedError", only));
        }
    }
    None
}

fn py_placeholder_returns(parsed: &ParsedFile) -> Vec<Finding> {
    parsed
        .nodes_of(&["return_statement"])
        .into_iter()
        .filter_map(|ret| {
            if ret.named_child_count() != 1 {
                return None;
            }
            let value = ret.named_child(0)?;
            if value.kind() != "string" {
                return None;
            }
            let raw = parsed.node_text(value);
            let inner = strip_quotes(raw)?;
            if !PLACEHOLDER_TEXT.is_match(inner) {
                return None;
            }
            Some(finding(
                parsed,
                ret,
                "STR-24",
                Severity::Error,
                PLACEHOLDER_RETURN_MSG.replace("{}", raw),
            ))
        })
        .collect()
}

fn is_noop_none_method(parsed: &ParsedFile, function: Node<'_>) -> bool {
    let Some(return_type) = function.child_by_field_name("return_type") else {
        return false;
    };
    if parsed.node_text(return_type).trim() != "None" {
        return false;
    }
    let parent = function.parent();
    let mut current = if parent.is_some_and(|node| node.kind() == "decorated_definition") {
        parent.and_then(|node| node.parent())
    } else {
        parent
    };
    while let Some(node) = current {
        if node.kind() == "class_definition" {
            return true;
        }
        if node.kind() == "function_definition" {
            return false;
        }
        current = node.parent();
    }
    false
}

fn python_stubs(parsed: &ParsedFile) -> Vec<Finding> {
    if parsed.path.ends_with(".pyi") {
        return Vec::new();
    }
    let mut findings = Vec::new();
    for function in parsed.nodes_of(&["function_definition"]) {
        if is_exempt_py_function(parsed, function) {
            continue;
        }
        let Some((kind, node)) = stub_kind_of_py_body(parsed, function) else {
            continue;
        };
        if kind == "NotImplementedError" {
            findings.push(finding(parsed, node, "STR-24", Severity::Error, NOT_IMPL_MSG));
        } else if !is_noop_none_method(parsed, function) {
            let name = function
                .child_by_field_name("name")
                .map(|node| parsed.node_text(node))
                .unwrap_or("<anonymous>");
            findings.push(finding(
                parsed,
                node,
                "STR-24",
                Severity::Warning,
                EMPTY_STUB_MSG.replacen("{}", kind, 1).replacen("{}", name, 1),
            ));
        }
    }
    findings.extend(py_placeholder_returns(parsed));
    findings
}

fn sole_script_throw<'a>(function: Node<'a>) -> Option<Node<'a>> {
    let body = function.child_by_field_name("body")?;
    if body.kind() != "statement_block" {
        return None;
    }
    let mut statements = children(body).into_iter().filter(|child| child.kind() != "comment");
    let first = statements.next()?;
    if statements.next().is_some() || first.kind() != "throw_statement" {
        None
    } else {
        Some(first)
    }
}

fn script_stubs(parsed: &ParsedFile) -> Vec<Finding> {
    if parsed.path.ends_with(".d.ts") || parsed.path.ends_with(".d.mts") || parsed.path.ends_with(".d.cts") {
        return Vec::new();
    }
    let mut findings = Vec::new();
    for function in parsed.nodes_of(SCRIPT_FN_KINDS) {
        let Some(throw) = sole_script_throw(function) else {
            continue;
        };
        let text = parsed.node_text(throw);
        if text.contains("Error") && THROW_STUB_TEXT.is_match(text) {
            let shortened: String = text.chars().take(60).collect();
            findings.push(finding(
                parsed,
                throw,
                "STR-24",
                Severity::Error,
                SCRIPT_THROW_MSG.replace("{}", &shortened),
            ));
        }
    }
    for ret in parsed.nodes_of(&["return_statement"]) {
        if ret.named_child_count() != 1 {
            continue;
        }
        let Some(value) = ret.named_child(0) else {
            continue;
        };
        if !matches!(value.kind(), "string" | "template_string") {
            continue;
        }
        let raw = parsed.node_text(value);
        let Some(inner) = strip_quotes(raw) else {
            continue;
        };
        if PLACEHOLDER_TEXT.is_match(inner) {
            findings.push(finding(
                parsed,
                ret,
                "STR-24",
                Severity::Error,
                PLACEHOLDER_RETURN_MSG.replace("{}", raw),
            ));
        }
    }
    findings
}

fn check_production_stubs(parsed: &ParsedFile) -> Vec<Finding> {
    if parsed.is_test || FIXTURE_PATH_RE.is_match(&parsed.path) {
        return Vec::new();
    }
    if parsed.language == Language::Python {
        python_stubs(parsed)
    } else if parsed.language.is_script() {
        script_stubs(parsed)
    } else {
        Vec::new()
    }
}

pub(crate) const PRODUCTION_STUBS: FileCheck = FileCheck {
    check_id: "STR-24",
    title: "Unimplemented Production Stubs and Placeholders",
    summary: concat!(
        "Non-test production functions containing unimplemented stubs (Python raise NotImplementedError, bare pass/... ",
        "outside @abstractmethod/@overload/ABC/Protocol/Exception classes; JS/TS throw new Error('not implemented'/'TODO')) ",
        "or returning literal placeholder strings ('TODO', 'FIXME', 'TBD', 'placeholder', 'not implemented')."
    ),
    languages: CheckLanguages::All,
    run: check_production_stubs,
};
