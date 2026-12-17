//! SAFE-22: JSX accessibility and semantic elements.

use rustc_hash::FxHashMap;
use tree_sitter::Node;

use super::common::{
    JSX_LANGUAGES, ScriptContext, has_spread_props, is_eligible, jsx_attributes, non_comment_children, tag_name,
};
use crate::checks::definitions::{CheckLanguages, FileCheck};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::{ParsedFile, line_of};

const CHECK_ID: &str = "SAFE-22";
const INSPECTED_TAGS: &[&str] = &["div", "span", "img", "a", "button"];
const NON_SEMANTIC_CLICK_TAGS: &[&str] = &["div", "span"];
const INTERACTIVE_TAGS: &[&str] = &["a", "button"];
const PRESENTATIONAL_ROLES: &[&str] = &["presentation", "none"];
const KEYBOARD_HANDLERS: &[&str] = &["onKeyDown", "onKeyUp", "onKeyPress"];
const PLACEHOLDER_HREFS: &[&str] = &["", "#"];
const CLICK_FIX: &str = "use '<button type=\"button\">' instead of a clickable non-semantic element";
const ALT_FIX: &str = "provide descriptive alt text or alt=\"\" for decorative images";
const ANCHOR_FIX: &str = "use '<button type=\"button\">' for actions or provide a real 'href'";
const FORM_BUTTON_TYPE_MSG: &str = "<button> inside <form> without explicit type= defaults to type=\"submit\"; specify type=\"button\" or type=\"submit\"";

fn string_attribute_value<'a>(parsed: &'a ParsedFile, value: Option<Node<'_>>) -> Option<&'a str> {
    let value = value?;
    match value.kind() {
        "string" => Some(parsed.node_text(value).trim_matches(['"', '\''])),
        "jsx_expression" => {
            let parts = non_comment_children(value);
            if parts.len() == 1 && matches!(parts[0].kind(), "string" | "template_string") {
                Some(parsed.node_text(parts[0]).trim_matches(['"', '\'', '`']))
            } else {
                None
            }
        }
        _ => None,
    }
}

fn is_nullish_attr(parsed: &ParsedFile, value: Option<Node<'_>>) -> bool {
    let Some(value) = value else {
        return false;
    };
    if value.kind() != "jsx_expression" {
        return false;
    }
    let parts = non_comment_children(value);
    if parts.len() != 1 {
        return false;
    }
    let mut inner = parts[0];
    while inner.kind() == "parenthesized_expression" {
        let inner_parts = non_comment_children(inner);
        if inner_parts.is_empty() {
            break;
        }
        inner = inner_parts[0];
    }
    matches!(inner.kind(), "null" | "undefined") || matches!(parsed.node_text(inner), "null" | "undefined")
}

fn is_stop_propagation_only(parsed: &ParsedFile, handler: Option<Node<'_>>) -> bool {
    let Some(handler) = handler else {
        return false;
    };
    if handler.kind() != "jsx_expression" {
        return false;
    }
    let parts = non_comment_children(handler);
    if parts.len() != 1 {
        return false;
    }
    let inner = parts[0];
    if !matches!(inner.kind(), "arrow_function" | "function_expression") {
        return false;
    }
    let Some(body) = inner.child_by_field_name("body") else {
        return false;
    };
    let expr = if body.kind() == "statement_block" {
        let statements = non_comment_children(body);
        if statements.len() != 1 || statements[0].kind() != "expression_statement" {
            return false;
        }
        let expression_parts = non_comment_children(statements[0]);
        if expression_parts.is_empty() {
            return false;
        }
        expression_parts[0]
    } else {
        body
    };
    expr.kind() == "call_expression"
        && parsed
            .text_of(expr.child_by_field_name("function"))
            .unwrap_or("")
            .ends_with(".stopPropagation")
}

fn is_placeholder_href(parsed: &ParsedFile, value: Option<Node<'_>>) -> bool {
    let Some(text) = string_attribute_value(parsed, value) else {
        return false;
    };
    let stripped = text.trim().to_lowercase();
    PLACEHOLDER_HREFS.contains(&stripped.as_str()) || stripped.starts_with("javascript:")
}

fn is_non_semantic_clickable(parsed: &ParsedFile, tag: &str, attrs: &FxHashMap<&str, Option<Node<'_>>>) -> bool {
    if !NON_SEMANTIC_CLICK_TAGS.contains(&tag) || !attrs.contains_key("onClick") {
        return false;
    }
    let role = attrs.get("role").copied().flatten();
    if string_attribute_value(parsed, role).is_some_and(|role| PRESENTATIONAL_ROLES.contains(&role)) {
        return false;
    }
    let missing_semantics =
        !attrs.contains_key("role") || KEYBOARD_HANDLERS.iter().all(|name| !attrs.contains_key(name));
    missing_semantics && !is_stop_propagation_only(parsed, attrs.get("onClick").copied().flatten())
}

fn might_flag_element(parsed: &ParsedFile, tag: &str, element: Node<'_>) -> bool {
    if !INSPECTED_TAGS.contains(&tag) {
        return false;
    }
    let element_text = parsed.node_text(element);
    if NON_SEMANTIC_CLICK_TAGS.contains(&tag) && !element_text.contains("onClick") {
        return false;
    }
    if tag == "a" && !element_text.contains("href") && !element_text.contains("onClick") {
        return false;
    }
    !has_spread_props(element)
}

fn ancestor_tag<'a>(parsed: &'a ParsedFile, element: Node<'_>, target_tags: &[&str]) -> Option<&'a str> {
    let mut holder = element.parent();
    if let Some(parent) = holder
        && parent.kind() == "jsx_element"
    {
        holder = parent.parent();
    }
    while let Some(current) = holder {
        if current.kind() == "jsx_element"
            && let Some(opening) = current.child_by_field_name("open_tag")
        {
            let tag = tag_name(parsed, opening);
            if target_tags.contains(&tag) {
                return Some(tag);
            }
        }
        holder = current.parent();
    }
    None
}

fn structural_element_finding(parsed: &ParsedFile, tag: &str, element: Node<'_>) -> Option<Finding> {
    if INTERACTIVE_TAGS.contains(&tag)
        && let Some(outer) = ancestor_tag(parsed, element, INTERACTIVE_TAGS)
    {
        return Some(Finding::code(
            parsed.path.clone(),
            line_of(element),
            CHECK_ID,
            Severity::Error,
            format!(
                "nested interactive '<{tag}>' inside '<{outer}>' breaks accessibility and causes HTML/hydration errors"
            ),
        ));
    }
    if tag == "button" && !has_spread_props(element) {
        let attrs = jsx_attributes(parsed, element);
        if !attrs.contains_key("type") && ancestor_tag(parsed, element, &["form"]).is_some() {
            return Some(Finding::code(
                parsed.path.clone(),
                line_of(element),
                CHECK_ID,
                Severity::Warning,
                FORM_BUTTON_TYPE_MSG,
            ));
        }
    }
    None
}

fn element_finding(parsed: &ParsedFile, element: Node<'_>) -> Option<Finding> {
    let tag = tag_name(parsed, element);
    if let Some(structural) = structural_element_finding(parsed, tag, element) {
        return Some(structural);
    }
    if tag == "button" || !might_flag_element(parsed, tag, element) {
        return None;
    }
    let attrs: FxHashMap<&str, Option<Node<'_>>> = jsx_attributes(parsed, element)
        .into_iter()
        .filter(|(_, value)| !is_nullish_attr(parsed, *value))
        .collect();
    if is_non_semantic_clickable(parsed, tag, &attrs) {
        return Some(Finding::code(
            parsed.path.clone(),
            line_of(element),
            CHECK_ID,
            Severity::Error,
            format!("clickable '<{tag}>' lacks role and keyboard handler; {CLICK_FIX}"),
        ));
    }
    if tag == "img" && !attrs.contains_key("alt") {
        return Some(Finding::code(
            parsed.path.clone(),
            line_of(element),
            CHECK_ID,
            Severity::Error,
            format!("'<img>' is missing an 'alt' attribute; {ALT_FIX}"),
        ));
    }
    if tag == "a"
        && ((attrs.contains_key("href") && is_placeholder_href(parsed, attrs.get("href").copied().flatten()))
            || (attrs.contains_key("onClick") && !attrs.contains_key("href")))
    {
        return Some(Finding::code(
            parsed.path.clone(),
            line_of(element),
            CHECK_ID,
            Severity::Error,
            format!("anchor used as a button or placeholder link; {ANCHOR_FIX}"),
        ));
    }
    None
}

pub fn check_jsx_accessibility(parsed: &ParsedFile) -> Vec<Finding> {
    let text = &parsed.text;
    if !is_eligible(parsed, JSX_LANGUAGES, false)
        || !text.contains('<')
        || !(text.contains("onClick")
            || text.contains("img")
            || text.contains("href")
            || text.contains("<button")
            || text.contains("<a"))
    {
        return Vec::new();
    }
    let context = ScriptContext::new(parsed);
    let mut findings = Vec::new();
    for element in context.jsx_openings() {
        if let Some(finding) = element_finding(parsed, *element) {
            findings.push(finding);
        }
    }
    findings
}

pub const CHECK: FileCheck = FileCheck {
    check_id: CHECK_ID,
    title: "JSX Accessibility and Semantic Elements",
    summary: "Non-semantic clickable <div>/<span> without role and keyboard handler, <img> without alt, and <a> used with placeholder/javascript: href or onClick without href in TSX/JSX. Elements spreading props are exempt.",
    languages: CheckLanguages::ScriptOnly,
    run: check_jsx_accessibility,
};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::checks::boundaries::frontend_a::common::tests::parse;
    use crate::syntax::Language;

    fn run(path: &str, source: &str) -> Vec<Finding> {
        check_jsx_accessibility(&parse(path, Language::Tsx, source))
    }

    fn lines(findings: &[Finding]) -> Vec<(usize, Severity)> {
        findings
            .iter()
            .map(|finding| (finding.line, finding.severity))
            .collect()
    }

    #[test]
    fn flags_non_semantic_clickable_elements_missing_alt_and_placeholder_links() {
        let source = "export function Toolbar({ onRun, props }: { onRun: () => void; props: Record<string, unknown> }) {\n  return (\n    <section>\n      <div onClick={onRun}>Bad</div>\n      <img src='/a.png' />\n      <a href='#'>Jump</a>\n      <a onClick={onRun}>Click</a>\n      <button type='button' onClick={onRun}>Good</button>\n      <div role='button' onClick={onRun} onKeyDown={onRun}>Accessible</div>\n      <div onClick={(event) => event.stopPropagation()}>Modal body</div>\n      <div role='presentation' onClick={onRun}>Backdrop</div>\n      <img src='/b.png' alt='' />\n      <img src='/c.png' {...props} />\n      <a href='/docs'>Docs</a>\n    </section>\n  );\n}\n";
        let findings = run("Toolbar.tsx", source);
        assert_eq!(
            lines(&findings),
            [
                (4, Severity::Error),
                (5, Severity::Error),
                (6, Severity::Error),
                (7, Severity::Error),
            ]
        );
        assert!(findings[0].message.starts_with("clickable '<div>'"));
    }

    #[test]
    fn flags_nullish_a11y_attrs_and_ignores_comments_in_jsx_and_stop_propagation() {
        let source = "export function Panel({ onRun }: { onRun: () => void }) {\n  return (\n    <section>\n      <img /* comment */ src='/a.png' alt={undefined} />\n      <a onClick={onRun} href={null}>Action</a>\n      <div role='button' onClick={onRun} onKeyDown={undefined}>Click</div>\n      <div onClick={(e) => { /* keep */ e.stopPropagation(); }}>Modal</div>\n      <img /* comment */ src='/b.png' /* alt */ alt='' />\n    </section>\n  );\n}\n";
        assert_eq!(
            lines(&run("Panel.tsx", source)),
            [(4, Severity::Error), (5, Severity::Error), (6, Severity::Error),]
        );
    }

    #[test]
    fn flags_nested_interactive_elements_and_form_buttons_without_type() {
        let source = "export function Form({ onRun }: { onRun: () => void }) {\n  return (\n    <form>\n      <button onClick={onRun}>Submit</button>\n      <a href='/x'><button type='button'>Nested</button></a>\n    </form>\n  );\n}\n";
        let findings = run("Form.tsx", source);
        assert_eq!(lines(&findings), [(4, Severity::Warning), (5, Severity::Error)]);
        assert!(findings[0].message.contains("defaults to type=\"submit\""));
    }

    #[test]
    fn flags_javascript_hrefs_and_ignores_jsx_files_without_targets() {
        let source = "export function Link() {\n  return <div><a href='javascript:void(0)'>Go</a></div>;\n}\n";
        assert_eq!(lines(&run("Link.tsx", source)), [(2, Severity::Error)]);
        let plain = "export function Plain() {\n  return <div className='p-4'>text</div>;\n}\n";
        assert!(run("Plain.tsx", plain).is_empty());
    }
}
