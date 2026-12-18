use super::components::{
    Entry, collect_local_bindings, declaration_entries, is_component_call, is_component_class, unwrap_parsed,
};
use super::{Bindings, CHECK_ID, JSX_SUFFIXES, MAX_REPORTED_EXPORTS, ROUTER_EXPORTS, TYPE_DECL_KINDS, has_token};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::parsing::returns_jsx;
use crate::syntax::{ParsedFile, line_of, named_children, node_text};
use tree_sitter::Node;
fn anonymous_default_finding(parsed: &ParsedFile, statement: Node<'_>) -> Option<Finding> {
    if !has_token(statement, "default") {
        return None;
    }
    let value = statement.child_by_field_name("value")?;
    let inner = unwrap_parsed(parsed, value, true);
    let is_anonymous = inner.kind() == "arrow_function"
        || (inner.kind() == "function_expression" && inner.child_by_field_name("name").is_none());
    if !is_anonymous || !returns_jsx(inner) {
        return None;
    }
    Some(Finding::code(
        parsed.path.clone(),
        line_of(statement),
        CHECK_ID,
        Severity::Warning,
        "anonymous default-exported React component breaks Vite Fast Refresh; use a named component",
    ))
}
fn declared_entries<'a>(parsed: &ParsedFile, declaration: Node<'a>, bindings: &Bindings) -> Vec<Entry<'a>> {
    if TYPE_DECL_KINDS.contains(&declaration.kind()) {
        return Vec::new();
    }
    declaration_entries(parsed, declaration, bindings)
        .into_iter()
        .filter(|(_, name, _)| !ROUTER_EXPORTS.contains(&name.as_str()))
        .collect()
}
fn bound_default_entry<'a>(
    parsed: &ParsedFile,
    statement: Node<'a>,
    inner: Node<'a>,
    bindings: &Bindings,
) -> Vec<Entry<'a>> {
    let name = node_text(&parsed.text, inner);
    match bindings.get(name) {
        Some(is_component) if !ROUTER_EXPORTS.contains(&name) => vec![(statement, name.to_string(), *is_component)],
        _ => Vec::new(),
    }
}
fn default_entry<'a>(parsed: &ParsedFile, statement: Node<'a>, value: Node<'a>, bindings: &Bindings) -> Vec<Entry<'a>> {
    let inner = unwrap_parsed(parsed, value, true);
    if inner.kind() == "identifier" {
        return bound_default_entry(parsed, statement, inner, bindings);
    }
    let is_function = matches!(inner.kind(), "arrow_function" | "function_expression");
    let is_class = inner.kind() == "class" && is_component_class(parsed, inner);
    let is_component = if is_function {
        returns_jsx(inner)
    } else {
        is_component_call(parsed, inner) || is_class
    };
    vec![(statement, String::from("default"), is_component)]
}
fn specifier_entry<'a>(parsed: &ParsedFile, spec: Node<'a>, bindings: &Bindings) -> Option<Entry<'a>> {
    let local = spec
        .child_by_field_name("name")
        .map(|name| node_text(&parsed.text, name))?;
    let is_component = *bindings.get(local)?;
    let exported = spec
        .child_by_field_name("alias")
        .map(|alias| node_text(&parsed.text, alias))
        .unwrap_or(local);
    (!ROUTER_EXPORTS.contains(&exported)).then(|| (spec, exported.to_string(), is_component))
}
fn clause_entries<'a>(parsed: &ParsedFile, statement: Node<'a>, bindings: &Bindings) -> Vec<Entry<'a>> {
    let Some(clause) = named_children(statement)
        .into_iter()
        .find(|child| child.kind() == "export_clause")
    else {
        return Vec::new();
    };
    named_children(clause)
        .into_iter()
        .filter(|spec| spec.kind() == "export_specifier" && !has_token(*spec, "type"))
        .filter_map(|spec| specifier_entry(parsed, spec, bindings))
        .collect()
}
pub fn classify_export<'a>(parsed: &ParsedFile, statement: Node<'a>, bindings: &Bindings) -> Vec<Entry<'a>> {
    if has_token(statement, "type") || statement.child_by_field_name("source").is_some() {
        return Vec::new();
    }
    if let Some(declaration) = statement.child_by_field_name("declaration") {
        return declared_entries(parsed, declaration, bindings);
    }
    if has_token(statement, "default")
        && let Some(value) = statement.child_by_field_name("value")
    {
        return default_entry(parsed, statement, value, bindings);
    }
    clause_entries(parsed, statement, bindings)
}
fn is_jsx_path(path: &str) -> bool {
    let suffix = std::path::Path::new(path)
        .extension()
        .map(|extension| format!(".{}", extension.to_string_lossy().to_lowercase()))
        .unwrap_or_default();
    JSX_SUFFIXES.contains(&suffix.as_str())
}
fn mixed_export_finding(
    parsed: &ParsedFile,
    components: &[Entry<'_>],
    non_components: &[Entry<'_>],
) -> Option<Finding> {
    let (first, _, _) = non_components.first()?;
    if components.is_empty() {
        return None;
    }
    let names = non_components
        .iter()
        .take(MAX_REPORTED_EXPORTS)
        .map(|(_, name, _)| name.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    Some(Finding::code(
        parsed.path.clone(),
        line_of(*first),
        CHECK_ID,
        Severity::Warning,
        format!("exports non-component value(s) ({names}) alongside React components, breaking Vite Fast Refresh"),
    ))
}
pub fn fast_refresh_findings(parsed: &ParsedFile) -> Vec<Finding> {
    if !parsed.has_kind("export_statement") || !is_jsx_path(&parsed.path) {
        return Vec::new();
    }
    let exports: Vec<Node<'_>> = named_children(parsed.root())
        .into_iter()
        .filter(|child| child.kind() == "export_statement")
        .collect();
    if exports.is_empty() {
        return Vec::new();
    }
    let bindings = collect_local_bindings(parsed);
    let mut findings: Vec<Finding> = exports
        .iter()
        .filter_map(|statement| anonymous_default_finding(parsed, *statement))
        .collect();
    let entries: Vec<Entry<'_>> = exports
        .iter()
        .flat_map(|statement| classify_export(parsed, *statement, &bindings))
        .collect();
    let (components, non_components): (Vec<Entry<'_>>, Vec<Entry<'_>>) =
        entries.into_iter().partition(|(_, _, is_component)| *is_component);
    findings.extend(mixed_export_finding(parsed, &components, &non_components));
    findings
}
