use tree_sitter::Node;

use super::super::common::{error, tail, warning};
use crate::reports::findings::Finding;
use crate::syntax::parsing::{line_of, owned_nodes};
use crate::syntax::python_scopes::ancestors;
use crate::syntax::{ParsedFile, named_children};

const CHECK_ID: &str = "SAFE-40";
const LEGACY_PACKAGES: &str = "jose|passlib|pytz|pkg_resources|distutils|async_asgi_testclient";
const OPTIONAL_IMPORT_ERRORS: &[&str] = &["ImportError", "ModuleNotFoundError"];
const EXCEPT_BOUNDARIES: &[&str] = &[
    "function_definition",
    "lambda",
    "class_definition",
    "except_clause",
    "except_group_clause",
];
const TRY_CLAUSE_KINDS: &[&str] = &["except_clause", "except_group_clause", "else_clause", "finally_clause"];
const UNCHAINED_MSG: &str =
    "raises a new exception inside except without chaining; use 'raise ... from err' (or 'from None')";
const REDUNDANT_TRY_MSG: &str = "redundant try/except that only re-raises; remove the try wrapper";

fn legacy_hint(root: &str) -> &'static str {
    match root {
        "jose" => "use 'PyJWT' instead of unmaintained 'python-jose'",
        "passlib" => "use 'pwdlib' or 'argon2-cffi' instead of 'passlib'",
        "pytz" => "use stdlib 'zoneinfo' instead of 'pytz'",
        "pkg_resources" => "use stdlib 'importlib.metadata' instead of 'pkg_resources'",
        "distutils" => "'distutils' was removed in Python 3.12; use 'setuptools' or stdlib alternatives",
        "async_asgi_testclient" => "use 'httpx.AsyncClient' with 'ASGITransport' instead of 'async_asgi_testclient'",
        _ => "",
    }
}

fn root_of<'text>(parsed: &'text ParsedFile, name: Node<'_>) -> &'text str {
    let target = name
        .child_by_field_name("name")
        .filter(|_| name.kind() == "aliased_import")
        .unwrap_or(name);
    parsed.node_text(target).split('.').next().unwrap_or("")
}

fn imported_roots<'text>(parsed: &'text ParsedFile, node: Node<'_>) -> Vec<&'text str> {
    if node.kind() == "import_statement" {
        return parsed
            .child_nodes_by_field(node, "name")
            .into_iter()
            .map(|name| root_of(parsed, name))
            .filter(|root| !root.is_empty())
            .collect();
    }
    let root = node
        .child_by_field_name("module_name")
        .filter(|module| module.kind() == "dotted_name")
        .map_or("", |module| parsed.node_text(module).split('.').next().unwrap_or(""));
    if root.is_empty() { Vec::new() } else { vec![root] }
}

fn clause_catches(parsed: &ParsedFile, clause: Node<'_>) -> bool {
    let Some(caught) = clause
        .child_by_field_name("value")
        .filter(|_| clause.kind() == "except_clause")
    else {
        return false;
    };
    let target = caught
        .named_child(0)
        .filter(|_| caught.kind() == "as_pattern")
        .unwrap_or(caught);
    parsed
        .node_text(target)
        .trim_matches(['(', ')'])
        .split(',')
        .any(|part| OPTIONAL_IMPORT_ERRORS.contains(&tail(part.trim())))
}

fn is_type_checking_if(parsed: &ParsedFile, holder: Node<'_>) -> bool {
    holder.kind() == "if_statement"
        && holder
            .child_by_field_name("condition")
            .is_some_and(|condition| tail(parsed.node_text(condition)) == "TYPE_CHECKING")
}

fn inline_import_owner<'a>(parsed: &'a ParsedFile, node: Node<'_>) -> Option<&'a str> {
    let mut child = node;
    for holder in ancestors(node) {
        if holder.kind() == "function_definition" {
            let name = parsed.function_name(holder);
            return (name != "__getattr__").then_some(name);
        }
        let guarded = holder.kind() == "try_statement"
            && holder.child_by_field_name("body") == Some(child)
            && named_children(holder)
                .into_iter()
                .any(|clause| clause_catches(parsed, clause));
        if is_type_checking_if(parsed, holder) || guarded {
            return None;
        }
        child = holder;
    }
    None
}

fn legacy_findings(parsed: &ParsedFile, node: Node<'_>) -> Vec<Finding> {
    let mut findings = Vec::new();
    for root in imported_roots(parsed, node) {
        let hint = legacy_hint(root);
        if !hint.is_empty() {
            let message = format!("imports legacy package '{root}'; {hint}");
            findings.push(error(parsed, CHECK_ID, line_of(node), message));
        }
    }
    findings
}

fn inline_finding(parsed: &ParsedFile, node: Node<'_>) -> Option<Finding> {
    let name = inline_import_owner(parsed, node)?;
    let message = format!("inline import inside function '{name}'; move imports to module top level");
    Some(error(parsed, CHECK_ID, line_of(node), message))
}

pub(super) fn import_findings(parsed: &ParsedFile) -> Vec<Finding> {
    let legacy = LEGACY_PACKAGES.split('|').any(|package| parsed.text.contains(package));
    let inline = !parsed.is_test && parsed.text.contains("def");
    if !legacy && !inline {
        return Vec::new();
    }
    let mut findings = Vec::new();
    for node in parsed.nodes_of(&["import_statement", "import_from_statement"]) {
        if legacy {
            findings.extend(legacy_findings(parsed, node));
        }
        if inline && let Some(finding) = inline_finding(parsed, node) {
            findings.push(finding);
        }
    }
    findings
}

fn clause_block(clause: Node<'_>) -> Option<Node<'_>> {
    let last_index = u32::try_from(clause.named_child_count().checked_sub(1)?).ok()?;
    clause.named_child(last_index).filter(|block| block.kind() == "block")
}

fn new_uncaught(node: Node<'_>) -> bool {
    let bare = (0..node.child_count()).all(|index| node.child(index).is_none_or(|child| child.kind() != "from"));
    node.kind() == "raise_statement"
        && node.named_child_count() > 0
        && bare
        && node.named_child(0).is_some_and(|raised| raised.kind() == "call")
}

fn unchained_raises(parsed: &ParsedFile, clause: Node<'_>) -> Vec<Finding> {
    let Some(block) = clause_block(clause) else {
        return Vec::new();
    };
    owned_nodes(block, EXCEPT_BOUNDARIES)
        .into_iter()
        .filter(|node| new_uncaught(*node))
        .map(|node| warning(parsed, CHECK_ID, line_of(node), UNCHAINED_MSG))
        .collect()
}

fn redundant_try_finding(parsed: &ParsedFile, try_statement: Node<'_>) -> Option<Finding> {
    let mut clauses = named_children(try_statement)
        .into_iter()
        .filter(|child| TRY_CLAUSE_KINDS.contains(&child.kind()));
    let clause = clauses.next()?;
    if clauses.next().is_some() || clause.kind() != "except_clause" {
        return None;
    }
    let statements: Vec<_> = named_children(clause_block(clause)?)
        .into_iter()
        .filter(|child| child.kind() != "comment")
        .collect();
    let bare_raise =
        statements.len() == 1 && statements[0].kind() == "raise_statement" && statements[0].named_child_count() == 0;
    bare_raise.then(|| warning(parsed, CHECK_ID, line_of(try_statement), REDUNDANT_TRY_MSG))
}

pub(super) fn exception_findings(parsed: &ParsedFile) -> Vec<Finding> {
    if parsed.is_test {
        return Vec::new();
    }
    let mut findings: Vec<Finding> = parsed
        .nodes_of(&["except_clause"])
        .into_iter()
        .filter(|_| parsed.text.contains("except"))
        .flat_map(|clause| unchained_raises(parsed, clause))
        .collect();
    findings.extend(
        parsed
            .nodes_of(&["try_statement"])
            .into_iter()
            .filter(|_| parsed.text.contains("try"))
            .filter_map(|statement| redundant_try_finding(parsed, statement)),
    );
    findings
}
