use tree_sitter::Node;

use super::super::common::{children, finding, tail};
use super::CHECK_ID;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::ParsedFile;
use crate::syntax::parsing::{line_of, owned_nodes};
use crate::syntax::python_scopes::ancestors;

const LEGACY_PACKAGES: &[(&str, &str)] = &[
    ("jose", "use 'PyJWT' instead of unmaintained 'python-jose'"),
    ("passlib", "use 'pwdlib' or 'argon2-cffi' instead of 'passlib'"),
    ("pytz", "use stdlib 'zoneinfo' instead of 'pytz'"),
    (
        "pkg_resources",
        "use stdlib 'importlib.metadata' instead of 'pkg_resources'",
    ),
    (
        "distutils",
        "'distutils' was removed in Python 3.12; use 'setuptools' or stdlib alternatives",
    ),
    (
        "async_asgi_testclient",
        "use 'httpx.AsyncClient' with 'ASGITransport' instead of 'async_asgi_testclient'",
    ),
];
const OPTIONAL_IMPORT_ERRORS: &[&str] = &["ImportError", "ModuleNotFoundError"];
const EXCEPT_BOUNDARIES: &[&str] = &[
    "function_definition",
    "function_declaration",
    "generator_function_declaration",
    "method_definition",
    "lambda",
    "arrow_function",
    "function_expression",
    "class_definition",
    "except_clause",
    "except_group_clause",
];
const TRY_CLAUSE_KINDS: &[&str] = &["except_clause", "except_group_clause", "else_clause", "finally_clause"];

fn import_target_root<'text>(parsed: &'text ParsedFile, name: Node<'_>) -> &'text str {
    let target = if name.kind() == "aliased_import" {
        name.child_by_field_name("name").unwrap_or(name)
    } else {
        name
    };
    parsed.node_text(target).split('.').next().unwrap_or("")
}

fn imported_roots<'text>(parsed: &'text ParsedFile, node: Node<'_>) -> Vec<&'text str> {
    if node.kind() == "import_statement" {
        return parsed
            .child_nodes_by_field(node, "name")
            .into_iter()
            .map(|name| import_target_root(parsed, name))
            .filter(|root| !root.is_empty())
            .collect();
    }
    let Some(module) = node.child_by_field_name("module_name") else {
        return Vec::new();
    };
    if module.kind() != "dotted_name" {
        return Vec::new();
    }
    let root = parsed.node_text(module).split('.').next().unwrap_or("");
    if root.is_empty() { Vec::new() } else { vec![root] }
}

fn clause_catches_import_error(parsed: &ParsedFile, clause: Node<'_>) -> bool {
    if clause.kind() != "except_clause" {
        return false;
    }
    let Some(mut caught) = clause.child_by_field_name("value") else {
        return false;
    };
    if caught.kind() == "as_pattern" && caught.named_child_count() > 0 {
        let Some(inner) = caught.named_child(0) else {
            return false;
        };
        caught = inner;
    }
    let raw = parsed.node_text(caught).trim_matches(['(', ')']);
    raw.split(',')
        .any(|part| OPTIONAL_IMPORT_ERRORS.contains(&tail(part.trim())))
}

fn catches_import_error(parsed: &ParsedFile, try_statement: Node<'_>) -> bool {
    children(try_statement)
        .into_iter()
        .any(|child| clause_catches_import_error(parsed, child))
}

fn is_type_checking_if(parsed: &ParsedFile, holder: Node<'_>) -> bool {
    if holder.kind() != "if_statement" {
        return false;
    }
    holder
        .child_by_field_name("condition")
        .map(|condition| tail(parsed.node_text(condition)) == "TYPE_CHECKING")
        .unwrap_or(false)
}

fn is_exempt_inline_import(parsed: &ParsedFile, node: Node<'_>) -> bool {
    let mut child = node;
    for holder in ancestors(node) {
        if holder.kind() == "function_definition" {
            return parsed.function_name(holder) == "__getattr__";
        }
        if is_type_checking_if(parsed, holder)
            || (holder.kind() == "try_statement"
                && holder.child_by_field_name("body") == Some(child)
                && catches_import_error(parsed, holder))
        {
            return true;
        }
        child = holder;
    }
    false
}

fn has_from_clause(statement: Node<'_>) -> bool {
    (0..statement.child_count()).any(|index| statement.child(index).is_some_and(|child| child.kind() == "from"))
}

fn is_bare_raise(statement: Node<'_>) -> bool {
    statement.kind() == "raise_statement" && statement.named_child_count() == 0
}

fn legacy_import_findings(parsed: &ParsedFile, node: Node<'_>) -> Vec<Finding> {
    let mut findings = Vec::new();
    for root in imported_roots(parsed, node) {
        if let Some((_, hint)) = LEGACY_PACKAGES.iter().find(|(package, _)| *package == root) {
            findings.push(finding(
                parsed,
                CHECK_ID,
                line_of(node),
                Severity::Error,
                format!("imports legacy package '{root}'; {hint}"),
            ));
        }
    }
    findings
}

fn import_findings(parsed: &ParsedFile) -> Vec<Finding> {
    let mut findings = Vec::new();
    for node in parsed.nodes_of(&["import_statement", "import_from_statement"]) {
        findings.extend(legacy_import_findings(parsed, node));
        if parsed.is_test {
            continue;
        }
        let enclosing = ancestors(node)
            .into_iter()
            .find(|holder| holder.kind() == "function_definition");
        if let Some(enclosing) = enclosing
            && !is_exempt_inline_import(parsed, node)
        {
            let name = parsed.function_name(enclosing);
            findings.push(finding(
                parsed,
                CHECK_ID,
                line_of(node),
                Severity::Error,
                format!("inline import inside function '{name}'; move imports to module top level"),
            ));
        }
    }
    findings
}

fn unchained_raises(parsed: &ParsedFile, clause: Node<'_>) -> Vec<Finding> {
    let mut findings = Vec::new();
    if clause.named_child_count() == 0 {
        return findings;
    }
    let Ok(last_index) = u32::try_from(clause.named_child_count() - 1) else {
        return findings;
    };
    let Some(block) = clause.named_child(last_index) else {
        return findings;
    };
    if block.kind() != "block" {
        return findings;
    }
    for node in owned_nodes(block, EXCEPT_BOUNDARIES) {
        if node.kind() != "raise_statement" || node.named_child_count() == 0 || has_from_clause(node) {
            continue;
        }
        if !node.named_child(0).is_some_and(|raised| raised.kind() == "call") {
            continue;
        }
        findings.push(finding(
            parsed,
            CHECK_ID,
            line_of(node),
            Severity::Warning,
            "raises a new exception inside except without chaining; use 'raise ... from err' (or 'from None')",
        ));
    }
    findings
}

fn redundant_try_finding(parsed: &ParsedFile, try_statement: Node<'_>) -> Option<Finding> {
    let clauses: Vec<_> = children(try_statement)
        .into_iter()
        .filter(|child| TRY_CLAUSE_KINDS.contains(&child.kind()))
        .collect();
    if clauses.len() != 1 || clauses[0].kind() != "except_clause" {
        return None;
    }
    let clause = clauses[0];
    if clause.named_child_count() == 0 {
        return None;
    }
    let last_index = u32::try_from(clause.named_child_count() - 1).ok()?;
    let block = clause.named_child(last_index)?;
    if block.kind() != "block" {
        return None;
    }
    let statements: Vec<_> = children(block)
        .into_iter()
        .filter(|child| child.kind() != "comment")
        .collect();
    if statements.len() != 1 || !is_bare_raise(statements[0]) {
        return None;
    }
    Some(finding(
        parsed,
        CHECK_ID,
        line_of(try_statement),
        Severity::Warning,
        "redundant try/except that only re-raises; remove the try wrapper",
    ))
}

fn exception_findings(parsed: &ParsedFile) -> Vec<Finding> {
    let mut findings = Vec::new();
    if parsed.is_test {
        return findings;
    }
    for clause in parsed.nodes_of(&["except_clause"]) {
        findings.extend(unchained_raises(parsed, clause));
    }
    for try_statement in parsed.nodes_of(&["try_statement"]) {
        if let Some(finding) = redundant_try_finding(parsed, try_statement) {
            findings.push(finding);
        }
    }
    findings
}

pub(super) fn imports_and_errors_findings(parsed: &ParsedFile) -> Vec<Finding> {
    let mut findings = import_findings(parsed);
    findings.extend(exception_findings(parsed));
    findings
}
