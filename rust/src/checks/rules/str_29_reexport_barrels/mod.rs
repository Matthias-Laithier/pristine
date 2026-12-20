#[cfg(test)]
mod tests;

use tree_sitter::Node;

use crate::checks::core::readability_python::contract::{
    children, finding, is_docstring_statement, is_future_import, is_python_init, migration_exempt, unwrap_expression,
};
use crate::checks::definitions::{CheckLanguages, FileCheck, FindingScope};
#[cfg(test)]
use crate::checks::rules::RustCoverage;
use crate::files::is_non_production_rust_or_test_support_target;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::parsing::compact_str;
use crate::syntax::{COMMENT_KINDS, Language, ParsedFile, is_in_rust_test_scope};

const BARREL_MESSAGE: &str =
    "Pure Python re-export module is banned; remove the barrel and import directly from the owning modules";
const RUST_BARREL_MESSAGE: &str = "Pure Rust re-export module outside a facade (lib.rs/mod.rs/prelude.rs) is redundant; remove the barrel and import directly from the owning modules";
const FACADE_FILES: &[&str] = &["lib.rs", "mod.rs", "main.rs", "prelude.rs"];

pub const CHECK: FileCheck = FileCheck {
    check_id: "STR-29",
    anchor: FindingScope::Line,
    title: "Re-Export Barrel Modules",
    summary: concat!(
        "Named Python .py modules whose only executable statements are imports (including a from-import), and Rust ",
        "non-facade modules whose only items are use declarations with unrestricted local pub use (crate::/self::/super::). ",
        "Python __init__.py (STR-20)/.pyi, Rust lib.rs/mod.rs/main.rs/prelude, restricted pub(...)/external/#[cfg]/#[doc(hidden)] ",
        "facades, tests, and migrations are exempt."
    ),
    languages: CheckLanguages::PythonAndRust,
    run: check_reexport_barrels,
};

#[cfg(test)]
pub const RUST_COVERAGE: Option<RustCoverage> = Some(RustCoverage::production(
    "src/orders/reexports.rs",
    "pub use crate::orders::model::Order;\n",
));

fn barrel_applies(parsed: &ParsedFile) -> bool {
    parsed.language == Language::Python
        && parsed.text.contains("from")
        && parsed.text.contains("import")
        && !is_python_init(parsed)
        && !parsed.path.ends_with(".pyi")
        && !parsed.is_test
        && !migration_exempt(parsed)
}

fn barrel_statements(parsed: &ParsedFile) -> Option<Vec<Node<'_>>> {
    let mut statements: Vec<Node<'_>> = children(parsed.root())
        .into_iter()
        .filter(|node| {
            let kind = unwrap_expression(*node).kind();
            kind != "comment" && kind != "pass_statement"
        })
        .collect();
    if statements.first().is_some_and(|node| is_docstring_statement(*node)) {
        statements.remove(0);
    }
    (!statements.is_empty()).then_some(statements)
}

fn first_regular_from_import<'a>(parsed: &ParsedFile, statements: &[Node<'a>]) -> Option<Node<'a>> {
    let mut first = None;
    for statement in statements.iter().map(|node| unwrap_expression(*node)) {
        if !matches!(
            statement.kind(),
            "import_statement" | "import_from_statement" | "future_import_statement"
        ) {
            return None;
        }
        if first.is_none() && statement.kind() == "import_from_statement" && !is_future_import(parsed, statement) {
            first = Some(statement);
        }
    }
    first
}

fn is_comment_or_attr(kind: &str) -> bool {
    COMMENT_KINDS.contains(&kind) || matches!(kind, "doc_comment" | "attribute_item" | "inner_attribute_item")
}

fn is_exempt_rust_facade(parsed: &ParsedFile) -> bool {
    let path = parsed.pure_path();
    let file_name = path.file_name().and_then(|name| name.to_str());
    is_non_production_rust_or_test_support_target(path)
        || file_name.is_some_and(|name| FACADE_FILES.contains(&name))
        || path
            .components()
            .filter_map(|component| component.as_os_str().to_str())
            .any(|name| matches!(name, "prelude" | "tests"))
}

fn is_cfg_or_doc_hidden_attr(text: &str) -> bool {
    let compact = compact_str(text);
    let inner = compact
        .strip_prefix("#![")
        .or_else(|| compact.strip_prefix("#["))
        .and_then(|rest| rest.strip_suffix(']'));
    inner.is_some_and(|value| value.starts_with("cfg(") || value == "doc(hidden)")
}

fn root_has_exempt_inner_attr(parsed: &ParsedFile) -> bool {
    children(parsed.root())
        .into_iter()
        .filter(|node| node.kind() == "inner_attribute_item")
        .any(|attr| is_cfg_or_doc_hidden_attr(parsed.node_text(attr)))
}

fn has_exempt_item_attr(parsed: &ParsedFile, item: Node<'_>) -> bool {
    let mut sibling = item.prev_named_sibling();
    while let Some(previous) = sibling {
        let kind = previous.kind();
        if kind == "attribute_item" && is_cfg_or_doc_hidden_attr(parsed.node_text(previous)) {
            return true;
        }
        if kind != "attribute_item" && !COMMENT_KINDS.contains(&kind) && kind != "doc_comment" {
            break;
        }
        sibling = previous.prev_named_sibling();
    }
    false
}

fn is_local_use_path(parsed: &ParsedFile, item: Node<'_>) -> bool {
    let Some(argument) = item.child_by_field_name("argument") else {
        return false;
    };
    let text = parsed.node_text(argument).trim_start();
    text.starts_with("crate::") || text.starts_with("self::") || text.starts_with("super::")
}

fn visibility_text<'a>(parsed: &'a ParsedFile, node: Node<'_>) -> Option<&'a str> {
    children(node)
        .into_iter()
        .find(|child| child.kind() == "visibility_modifier")
        .map(|vis| parsed.node_text(vis).trim())
}

fn first_unrestricted_local_reexport<'a>(parsed: &ParsedFile, items: &[Node<'a>]) -> Option<Node<'a>> {
    let mut first = None;
    for &item in items {
        let Some(vis) = visibility_text(parsed, item) else {
            continue;
        };
        if vis != "pub" || !is_local_use_path(parsed, item) {
            return None;
        }
        if first.is_none() {
            first = Some(item);
        }
    }
    first
}

fn check_rust_reexport_barrels(parsed: &ParsedFile) -> Vec<Finding> {
    if parsed.is_test
        || migration_exempt(parsed)
        || is_exempt_rust_facade(parsed)
        || !parsed.text.contains("pub")
        || !parsed.text.contains("use")
        || root_has_exempt_inner_attr(parsed)
    {
        return Vec::new();
    }
    let items: Vec<Node<'_>> = children(parsed.root())
        .into_iter()
        .filter(|node| !is_comment_or_attr(node.kind()))
        .collect();
    if items.is_empty()
        || items.iter().any(|item| item.kind() != "use_declaration")
        || items.iter().any(|item| has_exempt_item_attr(parsed, *item))
    {
        return Vec::new();
    }
    first_unrestricted_local_reexport(parsed, &items)
        .filter(|item| !is_in_rust_test_scope(parsed, *item))
        .map(|item| finding(parsed, item, "STR-29", Severity::Error, RUST_BARREL_MESSAGE))
        .into_iter()
        .collect()
}

fn check_reexport_barrels(parsed: &ParsedFile) -> Vec<Finding> {
    if parsed.language.is_rust() {
        return check_rust_reexport_barrels(parsed);
    }
    if !barrel_applies(parsed) {
        return Vec::new();
    }
    let Some(statements) = barrel_statements(parsed) else {
        return Vec::new();
    };
    first_regular_from_import(parsed, &statements)
        .map(|node| finding(parsed, node, "STR-29", Severity::Error, BARREL_MESSAGE))
        .into_iter()
        .collect()
}
