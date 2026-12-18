mod python;
mod rust;
mod script;

use std::sync::LazyLock;

use regex::Regex;
use tree_sitter::Node;

use crate::checks::definitions::{CheckLanguages, FileCheck};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::{Language, ParsedFile};

use super::contract::finding;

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

const PLACEHOLDER_RETURN_MSG: &str =
    "production function returns placeholder string {}; implement the real logic instead of shipping a stub";

static FIXTURE_PATH_RE: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r"(?i)(?:^|[/_.-])(?:fixture|fixtures|fake|fakes|mock|mocks|test[_-]context|testing)(?:$|[/_.-])").ok()
});
static PLACEHOLDER_TEXT: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r"(?i)^\s*(?:todo|fixme|tbd|placeholder|not implemented|unimplemented|stub)(?:[:!\s].*)?$").ok()
});
static THROW_STUB_TEXT: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?i)\b(?:not implemented|unimplemented|todo|fixme|stub)\b").ok());

fn check_production_stubs(parsed: &ParsedFile) -> Vec<Finding> {
    if parsed.is_test || fixture_path(&parsed.path) {
        return Vec::new();
    }
    if parsed.language == Language::Python {
        python::python_stubs(parsed)
    } else if parsed.language.is_script() {
        script::script_stubs(parsed)
    } else if parsed.language.is_rust() {
        rust::rust_stubs(parsed)
    } else {
        Vec::new()
    }
}

fn strip_quotes(raw: &str) -> Option<&str> {
    if raw.len() >= 6
        && (raw.starts_with("\"\"\"") && raw.ends_with("\"\"\"") || raw.starts_with("'''") && raw.ends_with("'''"))
    {
        return Some(&raw[3..raw.len() - 3]);
    }
    if raw.len() >= 2
        && raw.as_bytes().first() == raw.as_bytes().last()
        && matches!(raw.as_bytes().first(), Some(b'\'' | b'"' | b'`'))
    {
        return Some(&raw[1..raw.len() - 1]);
    }
    None
}

fn placeholder_return(parsed: &ParsedFile, ret: Node<'_>, kinds: &[&str]) -> Option<Finding> {
    if ret.named_child_count() != 1 {
        return None;
    }
    let value = ret.named_child(0)?;
    if !kinds.contains(&value.kind()) {
        return None;
    }
    let raw = parsed.node_text(value);
    if !placeholder_text(strip_quotes(raw)?) {
        return None;
    }
    Some(finding(
        parsed,
        ret,
        "STR-24",
        Severity::Error,
        PLACEHOLDER_RETURN_MSG.replace("{}", raw),
    ))
}

fn fixture_path(path: &str) -> bool {
    FIXTURE_PATH_RE.as_ref().is_some_and(|regex| regex.is_match(path))
}

fn placeholder_text(text: &str) -> bool {
    PLACEHOLDER_TEXT.as_ref().is_some_and(|regex| regex.is_match(text))
}

fn throw_stub_text(text: &str) -> bool {
    THROW_STUB_TEXT.as_ref().is_some_and(|regex| regex.is_match(text))
}
