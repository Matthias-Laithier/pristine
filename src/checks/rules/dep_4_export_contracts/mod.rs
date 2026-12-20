mod rust;
mod rust_target;
#[cfg(test)]
mod tests;

use tree_sitter::Node;

use crate::checks::definitions::{CheckLanguages, FileCheck, FindingScope};
#[cfg(test)]
use crate::checks::rules::RustCoverage;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::{ParsedFile, line_of, named_children};

const EXPORTS_ID: &str = "DEP-4";

pub const CHECK: FileCheck = FileCheck {
    check_id: EXPORTS_ID,
    anchor: FindingScope::Line,
    title: "Export Contracts",
    summary: concat!(
        "JS/TS: export * from a relative module in an index file. ",
        "Rust: public wildcard re-exports (pub use ...::*) of local modules, excluding prelude modules/targets, #[cfg(...)]-gated facades, and external crate facades. ",
        "Tests are exempt."
    ),
    languages: CheckLanguages::ScriptAndRust,
    run: check_export_contract,
};

#[cfg(test)]
pub const RUST_COVERAGE: Option<RustCoverage> = Some(RustCoverage::production(
    "src/orders/mod.rs",
    "pub use crate::orders::internal::*;\n",
));

fn star_export(statement: Node<'_>) -> bool {
    let mut cursor = statement.walk();
    let mut has_star = false;
    for child in statement.children(&mut cursor) {
        let kind = child.kind();
        if matches!(kind, "export_clause" | "namespace_export") {
            return false;
        }
        has_star |= kind == "*";
    }
    has_star
}

fn relative_source<'a>(parsed: &'a ParsedFile, statement: Node<'_>) -> Option<&'a str> {
    let source = parsed.text_of(statement.child_by_field_name("source")).unwrap_or("");
    source
        .trim_matches(|character| matches!(character, '\'' | '"'))
        .starts_with('.')
        .then_some(source)
}

fn script_findings(parsed: &ParsedFile) -> Vec<Finding> {
    named_children(parsed.root())
        .into_iter()
        .filter(|statement| statement.kind() == "export_statement")
        .filter(|statement| star_export(*statement))
        .filter_map(|statement| relative_source(parsed, statement).map(|source| (statement, source)))
        .map(|(statement, source)| {
            Finding::code(
                parsed.path.clone(),
                line_of(statement),
                EXPORTS_ID,
                Severity::Warning,
                format!("index re-exports every name of {source}; export the public names explicitly"),
            )
        })
        .collect()
}

fn index_path(path: &str) -> bool {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    name.rsplit_once('.')
        .filter(|(stem, _)| !stem.is_empty())
        .map_or(name, |(stem, _)| stem)
        == "index"
}

pub fn check_export_contract(parsed: &ParsedFile) -> Vec<Finding> {
    if parsed.language.is_rust() {
        return rust::rust_findings(parsed);
    }
    if !parsed.language.is_script()
        || !index_path(&parsed.path)
        || parsed.is_test
        || !parsed.text.contains("export")
        || memchr::memchr(b'*', parsed.text.as_bytes()).is_none()
    {
        return Vec::new();
    }
    script_findings(parsed)
}
