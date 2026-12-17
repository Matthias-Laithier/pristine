use crate::checks::definitions::{CheckLanguages, FileCheck};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::{ParsedFile, line_of, named_children};

const CHECK_ID: &str = "DEP-4";
const SUMMARY: &str = "JS/TS: export * from a relative module in an index file. Tests are exempt.";

fn script_findings(parsed: &ParsedFile) -> Vec<Finding> {
    if !parsed.text.contains('*') || !parsed.has_kind("export_statement") || parsed.is_test {
        return Vec::new();
    }
    let mut findings = Vec::new();
    for statement in named_children(parsed.root()) {
        if statement.kind() != "export_statement" {
            continue;
        }
        let mut cursor = statement.walk();
        let token_kinds: Vec<_> = statement.children(&mut cursor).map(|child| child.kind()).collect();
        let source = statement
            .child_by_field_name("source")
            .map(|node| parsed.node_text(node))
            .unwrap_or("");
        if token_kinds.contains(&"*")
            && !token_kinds
                .iter()
                .any(|kind| matches!(*kind, "export_clause" | "namespace_export"))
            && source
                .trim_matches(|character| matches!(character, '\'' | '"'))
                .starts_with('.')
        {
            findings.push(Finding::code(
                parsed.path.clone(),
                line_of(statement),
                CHECK_ID,
                Severity::Warning,
                format!("index re-exports every name of {source}; export the public names explicitly"),
            ));
        }
    }
    findings
}

pub fn check_export_contract(parsed: &ParsedFile) -> Vec<Finding> {
    if !parsed.language.is_script() {
        return Vec::new();
    }
    let slash = parsed.path.rfind('/');
    let backslash = parsed.path.rfind('\\');
    let start = match (slash, backslash) {
        (Some(left), Some(right)) => left.max(right) + 1,
        (Some(index), None) | (None, Some(index)) => index + 1,
        (None, None) => 0,
    };
    let name = &parsed.path[start..];
    let stem = name.rfind('.').filter(|dot| *dot > 0).map_or(name, |dot| &name[..dot]);
    (stem == "index").then(|| script_findings(parsed)).unwrap_or_default()
}

pub const CHECK: FileCheck = FileCheck {
    check_id: CHECK_ID,
    title: "Export Contracts",
    summary: SUMMARY,
    languages: CheckLanguages::ScriptOnly,
    run: check_export_contract,
};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::syntax::Language;

    const INDEX: &str = "export * from \"./delivery\";\nexport * from \"./types\";\nexport * as rendering from \"./rendering\";\nexport { sendInvoice } from \"./sending\";\nexport * from \"@invoices/core\";\n";

    fn findings(path: &str, language: Language) -> Vec<Finding> {
        let parsed = ParsedFile::parse(
            path.to_string(),
            language,
            INDEX.to_string(),
            path.starts_with("tests/"),
        )
        .expect("parse fixture");
        check_export_contract(&parsed)
    }

    #[test]
    fn reports_only_relative_star_exports_in_index() {
        let found = findings("invoices/index.ts", Language::TypeScript);
        assert_eq!(found.iter().map(|finding| finding.line).collect::<Vec<_>>(), [1, 2]);
        assert_eq!(
            found[0].message,
            "index re-exports every name of \"./delivery\"; export the public names explicitly"
        );
        assert!(findings("invoices/billing.js", Language::JavaScript).is_empty());
    }

    #[test]
    fn exempts_tests_and_python() {
        assert!(findings("tests/invoices/index.ts", Language::TypeScript).is_empty());
        let parsed = ParsedFile::parse(
            "invoices/__init__.py".to_string(),
            Language::Python,
            "from .delivery import send_invoice\n".to_string(),
            false,
        )
        .expect("parse fixture");
        assert!(check_export_contract(&parsed).is_empty());
    }
}
