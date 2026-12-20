use tree_sitter::Node;

use crate::checks::definitions::{CheckLanguages, FileCheck, FindingScope};
#[cfg(test)]
use crate::checks::rules::RustCoverage;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::calls::callee_of;
use crate::syntax::{Language, ParsedFile};

mod events;
mod support;
#[cfg(test)]
mod tests;

use support::{finding, unwrap_expression};

pub const CHECK: FileCheck = FileCheck {
    check_id: "TEST-8",
    anchor: FindingScope::Line,
    title: "React Testing Library Craft",
    summary: "React Testing Library anti-patterns in JS/TS/JSX/TSX test files importing @testing-library/: fragile DOM selector/child queries, user/DOM events fired inside waitFor() callbacks, and whole-DOM snapshots on container, baseElement, or asFragment().",
    languages: CheckLanguages::ScriptOnly,
    run,
};

#[cfg(test)]
pub const RUST_COVERAGE: Option<RustCoverage> = None;

const DOM_QUERY_MESSAGE: &str =
    "query by accessible role/label (getByRole, getByLabelText) instead of fragile DOM selectors";
const SNAPSHOT_MESSAGE: &str =
    "avoid whole-DOM snapshots that couple tests to markup and Tailwind classes; assert visible behavior";
const RTL_MARKERS: &[&str] = &["fireEvent", "userEvent", "waitFor(", "screen."];
const TESTING_LIBRARY: &str = "@testing-library/";
const FRAGILE_PROPERTIES: &[&str] = &["querySelector", "querySelectorAll", "getElementsByClassName"];
const CONTAINER_CHILDREN: &[&str] = &["firstChild", "children"];
const SNAPSHOT_MATCHERS: &[&str] = &["toMatchSnapshot", "toMatchInlineSnapshot"];
const WHOLE_DOM_TARGETS: &[&str] = &["container", "baseElement"];
const EXPECT_CALLEES: &[&str] = &["expect", "expect.soft"];

fn needs_check(parsed: &ParsedFile) -> bool {
    let has_rtl = parsed.text.contains(TESTING_LIBRARY)
        || (parsed.language == Language::Tsx && RTL_MARKERS.iter().any(|marker| parsed.text.contains(marker)));
    parsed.is_test && parsed.language.is_script() && has_rtl
}

fn is_container_ref(parsed: &ParsedFile, node: Option<Node<'_>>) -> bool {
    let Some(expression) = unwrap_expression(node) else {
        return false;
    };
    if expression.kind() == "identifier" {
        return parsed.node_text(expression) == "container";
    }
    expression.kind() == "member_expression"
        && parsed.text_of(expression.child_by_field_name("property")) == Some("container")
}

fn is_fragile_query(parsed: &ParsedFile, call: Node<'_>) -> bool {
    let Some(function) = call
        .child_by_field_name("function")
        .filter(|function| function.kind() == "member_expression")
    else {
        return false;
    };
    parsed
        .text_of(function.child_by_field_name("property"))
        .is_some_and(|property| FRAGILE_PROPERTIES.contains(&property))
}

fn dom_call_findings(parsed: &ParsedFile, findings: &mut Vec<Finding>) {
    if !parsed.text.contains("querySelector") && !parsed.text.contains("getElementsByClassName") {
        return;
    }
    for call in parsed.nodes_of(&["call_expression"]) {
        if is_fragile_query(parsed, call) {
            findings.push(finding(parsed, call, Severity::Warning, DOM_QUERY_MESSAGE));
        }
    }
}

fn container_property_findings(parsed: &ParsedFile, findings: &mut Vec<Finding>) {
    if !parsed.text.contains("container") || (!parsed.text.contains("firstChild") && !parsed.text.contains("children"))
    {
        return;
    }
    for member in parsed.nodes_of(&["member_expression"]) {
        let container_child = parsed
            .text_of(member.child_by_field_name("property"))
            .is_some_and(|property| CONTAINER_CHILDREN.contains(&property));
        if container_child && is_container_ref(parsed, member.child_by_field_name("object")) {
            findings.push(finding(parsed, member, Severity::Warning, DOM_QUERY_MESSAGE));
        }
    }
}

fn is_whole_dom_target(parsed: &ParsedFile, node: Option<Node<'_>>) -> bool {
    let Some(expression) = unwrap_expression(node) else {
        return false;
    };
    match expression.kind() {
        "identifier" => WHOLE_DOM_TARGETS.contains(&parsed.node_text(expression)),
        "member_expression" => parsed
            .text_of(expression.child_by_field_name("property"))
            .is_some_and(|property| WHOLE_DOM_TARGETS.contains(&property)),
        "call_expression" => {
            let callee = callee_of(&parsed.text, expression);
            callee == "asFragment" || callee.ends_with(".asFragment")
        }
        _ => false,
    }
}

fn snapshot_expect<'a>(parsed: &ParsedFile, call: Node<'a>) -> Option<Node<'a>> {
    let function = call.child_by_field_name("function")?;
    if function.kind() != "member_expression" {
        return None;
    }
    let matcher = parsed.text_of(function.child_by_field_name("property"))?;
    if !SNAPSHOT_MATCHERS.contains(&matcher) {
        return None;
    }
    let expect_call = unwrap_expression(function.child_by_field_name("object"))?;
    if expect_call.kind() != "call_expression" {
        return None;
    }
    EXPECT_CALLEES
        .contains(&callee_of(&parsed.text, expect_call).as_ref())
        .then_some(expect_call)
}

fn snapshot_findings(parsed: &ParsedFile, findings: &mut Vec<Finding>) {
    if !parsed.text.contains("toMatchSnapshot") && !parsed.text.contains("toMatchInlineSnapshot") {
        return;
    }
    for call in parsed.nodes_of(&["call_expression"]) {
        let Some(expect_call) = snapshot_expect(parsed, call) else {
            continue;
        };
        let Some(arguments) = expect_call.child_by_field_name("arguments") else {
            continue;
        };
        if arguments.named_child_count() > 0 && is_whole_dom_target(parsed, arguments.named_child(0)) {
            findings.push(finding(parsed, call, Severity::Warning, SNAPSHOT_MESSAGE));
        }
    }
}

fn run(parsed: &ParsedFile) -> Vec<Finding> {
    if !needs_check(parsed) {
        return Vec::new();
    }
    let mut findings = Vec::new();
    dom_call_findings(parsed, &mut findings);
    container_property_findings(parsed, &mut findings);
    events::waitfor_side_effect_findings(parsed, &mut findings);
    snapshot_findings(parsed, &mut findings);
    findings.sort_by_key(|finding| finding.line);
    findings
}
