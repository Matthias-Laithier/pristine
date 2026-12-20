mod python;
#[cfg(test)]
mod tests;

use std::sync::LazyLock;

use regex::Regex;
use tree_sitter::Node;

use crate::checks::core::readability_python::contract::{children, finding, placeholder_return};
use crate::checks::definitions::{CheckLanguages, FileCheck, FindingScope, NodeVisitor, VisitorFileCheck};
#[cfg(test)]
use crate::checks::rules::RustCoverage;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::is_in_rust_test_scope;
use crate::syntax::{Language, ParsedFile};

pub const CHECK: VisitorFileCheck = VisitorFileCheck {
    check: FileCheck {
        check_id: "STR-24",
        anchor: FindingScope::Line,
        title: "Unimplemented Production Stubs and Placeholders",
        summary: concat!(
            "Non-test production functions containing unimplemented stubs (Python raise NotImplementedError, bare pass/... ",
            "outside @abstractmethod/@overload/ABC/Protocol/Exception classes; JS/TS throw new Error('not implemented'/'TODO'); ",
            "Rust todo!()/unimplemented!() outside test scopes) or returning literal placeholder strings ",
            "('TODO', 'FIXME', 'TBD', 'placeholder', 'not implemented')."
        ),
        languages: CheckLanguages::All,
        run: check_production_stubs,
    },
    visitor: NodeVisitor::Stateless {
        kinds: visitor_kinds,
        prefilter: visitor_prefilter,
        visit: visit_node,
    },
};

#[cfg(test)]
pub const RUST_COVERAGE: Option<RustCoverage> = Some(RustCoverage::production(
    "src/stub.rs",
    "fn pending() -> usize { todo!() }\n",
));

const PYTHON_STUB_KINDS: &[&str] = &["function_definition", "return_statement"];
const SCRIPT_STUB_KINDS: &[&str] = &[
    "function_declaration",
    "method_definition",
    "arrow_function",
    "function_expression",
    "return_statement",
];
const RUST_STUB_KINDS: &[&str] = &["macro_invocation"];
const RUST_STUB_MACROS: &[&str] = &["todo", "unimplemented"];
const RUST_STUB_MSG: &str = "unimplemented production stub '{}!()'; implement the behavior or remove the placeholder";
const SCRIPT_THROW_MSG: &str =
    "unimplemented production stub throws '{}'; implement the behavior instead of shipping a placeholder";

static FIXTURE_PATH_RE: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r"(?i)(?:^|[/_.-])(?:fixture|fixtures|fake|fakes|mock|mocks|test[_-]context|testing)(?:$|[/_.-])").ok()
});
static THROW_STUB_TEXT: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?i)\b(?:not implemented|unimplemented|todo|fixme|stub)\b").ok());

fn visitor_kinds(language: Language) -> &'static [&'static str] {
    match language {
        Language::Python => PYTHON_STUB_KINDS,
        Language::Rust => RUST_STUB_KINDS,
        Language::JavaScript | Language::TypeScript | Language::Tsx => SCRIPT_STUB_KINDS,
    }
}

fn visitor_prefilter(parsed: &ParsedFile) -> bool {
    if parsed.is_test || fixture_path(&parsed.path) {
        return false;
    }
    match parsed.language {
        Language::Python => !parsed.path.ends_with(".pyi"),
        Language::Rust => true,
        Language::JavaScript | Language::TypeScript | Language::Tsx => !is_declaration_file(&parsed.path),
    }
}

fn visit_node(parsed: &ParsedFile, node: Node<'_>, out: &mut Vec<Finding>) {
    let hit = match parsed.language {
        Language::Rust => rust_stub_finding(parsed, node),
        Language::Python if node.kind() == "return_statement" => placeholder_return(parsed, node, &["string"]),
        Language::Python => python::python_function_stub(parsed, node),
        _ if node.kind() == "return_statement" => placeholder_return(parsed, node, &["string", "template_string"]),
        _ => throw_finding(parsed, node),
    };
    if let Some(found) = hit {
        out.push(found);
    }
}

fn check_production_stubs(parsed: &ParsedFile) -> Vec<Finding> {
    CHECK.visitor.run(parsed)
}

fn rust_stub_finding(parsed: &ParsedFile, node: Node<'_>) -> Option<Finding> {
    if is_in_rust_test_scope(parsed, node) {
        return None;
    }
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
