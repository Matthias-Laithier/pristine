use std::sync::LazyLock;

use regex::Regex;
use tree_sitter::Node;

use crate::checks::core::readability_basic::greppable_names::rust_inside_test_code;
use crate::checks::definitions::{CheckLanguages, FileCheck};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::{Language, ParsedFile};

use super::contract::{SCRIPT_FUNCTION_KINDS, children, finding, placeholder_return};
use super::python_stubs::python_stubs;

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

const RUST_STUB_MACROS: &[&str] = &["todo", "unimplemented"];
const RUST_STUB_MSG: &str = "unimplemented production stub '{}!()'; implement the behavior or remove the placeholder";
const SCRIPT_THROW_MSG: &str =
    "unimplemented production stub throws '{}'; implement the behavior instead of shipping a placeholder";

static FIXTURE_PATH_RE: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r"(?i)(?:^|[/_.-])(?:fixture|fixtures|fake|fakes|mock|mocks|test[_-]context|testing)(?:$|[/_.-])").ok()
});
static THROW_STUB_TEXT: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?i)\b(?:not implemented|unimplemented|todo|fixme|stub)\b").ok());

fn check_production_stubs(parsed: &ParsedFile) -> Vec<Finding> {
    if parsed.is_test || fixture_path(&parsed.path) {
        return Vec::new();
    }
    if parsed.language == Language::Python {
        python_stubs(parsed)
    } else if parsed.language.is_script() {
        script_stubs(parsed)
    } else if parsed.language.is_rust() {
        rust_stubs(parsed)
    } else {
        Vec::new()
    }
}

fn rust_stubs(parsed: &ParsedFile) -> Vec<Finding> {
    parsed
        .nodes_of(&["macro_invocation"])
        .into_iter()
        .filter(|node| !rust_inside_test_code(parsed, *node))
        .filter_map(|node| {
            let macro_name = parsed.node_text(node.child_by_field_name("macro")?);
            let name = macro_name.rsplit("::").next().unwrap_or(macro_name);
            RUST_STUB_MACROS.contains(&name).then(|| {
                finding(
                    parsed,
                    node,
                    "STR-24",
                    Severity::Error,
                    RUST_STUB_MSG.replace("{}", name),
                )
            })
        })
        .collect()
}

fn fixture_path(path: &str) -> bool {
    FIXTURE_PATH_RE.as_ref().is_some_and(|regex| regex.is_match(path))
}

fn throw_stub_text(text: &str) -> bool {
    THROW_STUB_TEXT.as_ref().is_some_and(|regex| regex.is_match(text))
}

fn sole_script_throw<'a>(function: Node<'a>) -> Option<Node<'a>> {
    let body = function
        .child_by_field_name("body")
        .filter(|body| body.kind() == "statement_block")?;
    let mut statements = children(body).into_iter().filter(|child| child.kind() != "comment");
    let first = statements.next()?;
    (statements.next().is_none() && first.kind() == "throw_statement").then_some(first)
}

fn throw_finding(parsed: &ParsedFile, function: Node<'_>) -> Option<Finding> {
    let throw = sole_script_throw(function)?;
    let text = parsed.node_text(throw);
    if !text.contains("Error") || !throw_stub_text(text) {
        return None;
    }
    let shortened: String = text.chars().take(60).collect();
    Some(finding(
        parsed,
        throw,
        "STR-24",
        Severity::Error,
        SCRIPT_THROW_MSG.replace("{}", &shortened),
    ))
}

fn is_declaration_file(path: &str) -> bool {
    [".d.ts", ".d.mts", ".d.cts"]
        .iter()
        .any(|suffix| path.ends_with(suffix))
}

fn script_stubs(parsed: &ParsedFile) -> Vec<Finding> {
    if is_declaration_file(&parsed.path) {
        return Vec::new();
    }
    let mut findings: Vec<_> = parsed
        .nodes_of(SCRIPT_FUNCTION_KINDS)
        .into_iter()
        .filter_map(|function| throw_finding(parsed, function))
        .collect();
    findings.extend(
        parsed
            .nodes_of(&["return_statement"])
            .into_iter()
            .filter_map(|ret| placeholder_return(parsed, ret, &["string", "template_string"])),
    );
    findings
}
