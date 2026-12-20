mod rules;
use crate::checks::boundaries::frontend_a::common::{
    JSX_LANGUAGES, JsxAttrs, ScriptContext, check_finding, has_spread_props, is_eligible, jsx_attributes,
    non_comment_children, tag_name,
};
use crate::checks::definitions::{CheckLanguages, FileCheck, FindingScope};
#[cfg(test)]
use crate::checks::rules::RustCoverage;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::ParsedFile;
use rules::{
    clickable_finding, image_finding, is_nullish_attr, is_placeholder_href, might_flag_element,
    structural_element_finding,
};
use tree_sitter::Node;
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
pub const CHECK: FileCheck = FileCheck {
    check_id: CHECK_ID,
    anchor: FindingScope::Line,
    title: "JSX Accessibility and Semantic Elements",
    summary: "Non-semantic clickable <div>/<span> without role and keyboard handler, <img> without alt, and <a> used with placeholder/javascript: href or onClick without href in TSX/JSX. Elements spreading props are exempt.",
    languages: CheckLanguages::ScriptOnly,
    run: check_jsx_accessibility,
};

#[cfg(test)]
pub const RUST_COVERAGE: Option<RustCoverage> = None;
fn anchor_finding(parsed: &ParsedFile, tag: &str, element: Node<'_>, attrs: &JsxAttrs<'_, '_>) -> Option<Finding> {
    let placeholder = attrs.contains_key("href") && is_placeholder_href(parsed, attrs.get("href").copied().flatten());
    let missing_href = attrs.contains_key("onClick") && !attrs.contains_key("href");
    (tag == "a" && (placeholder || missing_href)).then(|| {
        check_finding!(
            parsed,
            element,
            Severity::Error,
            format!("anchor used as a button or placeholder link; {ANCHOR_FIX}")
        )
    })
}

fn element_finding(parsed: &ParsedFile, element: Node<'_>) -> Option<Finding> {
    let tag = tag_name(parsed, element);
    if let Some(structural) = structural_element_finding(parsed, tag, element) {
        return Some(structural);
    }
    if tag == "button" || !might_flag_element(parsed, tag, element) {
        return None;
    }
    let attrs = jsx_attributes(parsed, element)
        .into_iter()
        .filter(|(_, value)| !is_nullish_attr(parsed, *value))
        .collect();
    clickable_finding(parsed, tag, element, &attrs)
        .or_else(|| image_finding(parsed, tag, element, &attrs))
        .or_else(|| anchor_finding(parsed, tag, element, &attrs))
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
#[cfg(test)]
mod tests {
    use super::*;
    use crate::checks::boundaries::frontend_a::common::test_cases;
    use crate::checks::boundaries::frontend_a::common::tests::{E, W, lines, parse};
    use crate::syntax::Language;

    fn run(path: &str, source: &str) -> Vec<Finding> {
        check_jsx_accessibility(&parse(path, Language::Tsx, source))
    }
    test_cases! {
    source, findings;
        flags_non_semantic_clickable_elements_missing_alt_and_placeholder_links => (|source: &str| run("Toolbar.tsx", source), concat!(
            "export function Toolbar({ onRun, props }: { onRun: () => void; props: Record<string, unknown> }) {\n  return (\n    <section>\n      <div onClick={onRun}>Bad</div>\n      <img src='/a.png' />\n      <a href='#'>Jump</a>\n      <a onClick={onRun}>Clic",
            "k</a>\n      <button type='button' onClick={onRun}>Good</button>\n      <div role='button' onClick={onRun} onKeyDown={onRun}>Accessible</div>\n      <div onClick={(event) => event.stopPropagation()}>Modal body</div>\n      <div role='presentation' on",
            "Click={onRun}>Backdrop</div>\n      <img src='/b.png' alt='' />\n      <img src='/c.png' {...props} />\n      <a href='/docs'>Docs</a>\n    </section>\n  );\n}\n",
            ), [(4, E), (5, E), (6, E), (7, E)], {
            assert!(findings[0].message.starts_with("clickable '<div>'"));
        }),
        flags_nullish_a11y_attrs_and_ignores_comments_in_jsx_and_stop_propagation => (|source: &str| run("Panel.tsx", source), concat!(
            "export function Panel({ onRun }: { onRun: () => void }) {\n  return (\n    <section>\n      <img /* comment */ src='/a.png' alt={undefined} />\n      <a onClick={onRun} href={null}>Action</a>\n      <div role='button' onClick={onRun} onKeyDown={undef",
            "ined}>Click</div>\n      <div onClick={(e) => { /* keep */ e.stopPropagation(); }}>Modal</div>\n      <img /* comment */ src='/b.png' /* alt */ alt='' />\n    </section>\n  );\n}\n",
            ), [(4, E), (5, E), (6, E)]),
    }

    #[test]
    fn flags_nested_interactive_elements_and_form_buttons_without_type() {
        let source = "export function Form({ onRun }: { onRun: () => void }) {\n  return (\n    <form>\n      <button onClick={onRun}>Submit</button>\n      <a href='/x'><button type='button'>Nested</button></a>\n    </form>\n  );\n}\n";
        let findings = run("Form.tsx", source);
        assert_eq!(lines(&findings), [(4, W), (5, E)]);
        assert!(findings[0].message.contains("defaults to type=\"submit\""));
    }

    #[test]
    fn flags_javascript_hrefs_and_ignores_jsx_files_without_targets() {
        let source = "export function Link() {\n  return <div><a href='javascript:void(0)'>Go</a></div>;\n}\n";
        assert_eq!(lines(&run("Link.tsx", source)), [(2, E)]);
        let plain = "export function Plain() {\n  return <div className='p-4'>text</div>;\n}\n";
        assert!(run("Plain.tsx", plain).is_empty());
    }
}
