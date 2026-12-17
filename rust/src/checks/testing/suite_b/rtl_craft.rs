use rustc_hash::FxHashSet;
use tree_sitter::Node;

use crate::reports::findings::{Finding, Severity};
use crate::syntax::calls::callee_of;
use crate::syntax::parsing::owned_nodes;
use crate::syntax::{FUNCTION_KINDS, Language, ParsedFile, line_of};

const CHECK_ID: &str = "TEST-8";
const DOM_QUERY_MESSAGE: &str =
    "query by accessible role/label (getByRole, getByLabelText) instead of fragile DOM selectors";
const WAITFOR_EVENT_MESSAGE: &str =
    "do not fire user/DOM events inside waitFor(); waitFor retries and re-triggers side effects";
const SNAPSHOT_MESSAGE: &str =
    "avoid whole-DOM snapshots that couple tests to markup and Tailwind classes; assert visible behavior";
const RTL_MARKERS: &[&str] = &["fireEvent", "userEvent", "waitFor(", "screen."];
const USER_EVENT_METHODS: &[&str] = &[
    "click",
    "dblClick",
    "tripleClick",
    "type",
    "clear",
    "selectOptions",
    "deselectOptions",
    "upload",
    "hover",
    "unhover",
    "keyboard",
    "pointer",
    "tab",
    "paste",
    "copy",
    "cut",
];

fn finding(parsed: &ParsedFile, node: Node<'_>, severity: Severity, message: &'static str) -> Finding {
    Finding::code(parsed.path.clone(), line_of(node), CHECK_ID, severity, message)
}

fn unwrap<'tree>(mut node: Option<Node<'tree>>) -> Option<Node<'tree>> {
    while let Some(current) = node {
        if !matches!(current.kind(), "parenthesized_expression" | "await_expression") {
            return Some(current);
        }
        node = if current.named_child_count() > 0 {
            current.named_child(0)
        } else {
            None
        };
    }
    node
}

fn is_container_ref(parsed: &ParsedFile, node: Option<Node<'_>>) -> bool {
    let Some(expression) = unwrap(node) else {
        return false;
    };
    if expression.kind() == "identifier" {
        return parsed.node_text(expression) == "container";
    }
    expression.kind() == "member_expression"
        && parsed.text_of(expression.child_by_field_name("property")) == Some("container")
}

fn dom_call_findings(parsed: &ParsedFile, findings: &mut Vec<Finding>) {
    if !parsed.text.contains("querySelector") && !parsed.text.contains("getElementsByClassName") {
        return;
    }
    for call in parsed.nodes_of(&["call_expression"]) {
        let Some(function) = call.child_by_field_name("function") else {
            continue;
        };
        if function.kind() == "member_expression"
            && matches!(
                parsed.text_of(function.child_by_field_name("property")),
                Some("querySelector" | "querySelectorAll" | "getElementsByClassName")
            )
        {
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
        if matches!(
            parsed.text_of(member.child_by_field_name("property")),
            Some("firstChild" | "children")
        ) && is_container_ref(parsed, member.child_by_field_name("object"))
        {
            findings.push(finding(parsed, member, Severity::Warning, DOM_QUERY_MESSAGE));
        }
    }
}

fn user_event_bindings<'a>(parsed: &'a ParsedFile) -> FxHashSet<&'a str> {
    let mut names = FxHashSet::default();
    if !parsed.text.contains("userEvent") || !parsed.text.contains("setup") {
        return names;
    }
    for node in parsed.nodes_of(&["variable_declarator", "assignment_expression"]) {
        let declaration = node.kind() == "variable_declarator";
        let target = node.child_by_field_name(if declaration { "name" } else { "left" });
        let value = unwrap(node.child_by_field_name(if declaration { "value" } else { "right" }));
        if target.is_some_and(|target| target.kind() == "identifier")
            && value.is_some_and(|value| {
                value.kind() == "call_expression" && callee_of(&parsed.text, value) == "userEvent.setup"
            })
            && let Some(target) = target
        {
            names.insert(parsed.node_text(target));
        }
    }
    names
}

fn is_event_side_effect(parsed: &ParsedFile, call: Node<'_>, user_variables: &FxHashSet<&str>) -> bool {
    let callee = callee_of(&parsed.text, call);
    if callee == "fireEvent" || callee.starts_with("fireEvent.") || callee.starts_with("userEvent.") {
        return true;
    }
    if user_variables.is_empty() {
        return false;
    }
    let Some(function) = call.child_by_field_name("function") else {
        return false;
    };
    if function.kind() != "member_expression" {
        return false;
    }
    let Some(object) = unwrap(function.child_by_field_name("object")) else {
        return false;
    };
    object.kind() == "identifier"
        && user_variables.contains(parsed.node_text(object))
        && parsed
            .text_of(function.child_by_field_name("property"))
            .is_some_and(|property| USER_EVENT_METHODS.contains(&property))
}

fn waitfor_body<'tree>(parsed: &ParsedFile, call: Node<'tree>) -> Option<Node<'tree>> {
    let callee = callee_of(&parsed.text, call);
    if callee != "waitFor" && !callee.ends_with(".waitFor") {
        return None;
    }
    let arguments = call.child_by_field_name("arguments")?;
    if arguments.named_child_count() == 0 {
        return None;
    }
    let first = unwrap(arguments.named_child(0))?;
    if !matches!(first.kind(), "arrow_function" | "function_expression") {
        return None;
    }
    let body = first.child_by_field_name("body")?;
    (!FUNCTION_KINDS.contains(&body.kind())).then_some(body)
}

fn callback_events(
    parsed: &ParsedFile,
    body: Node<'_>,
    user_variables: &FxHashSet<&str>,
    seen: &mut FxHashSet<usize>,
    findings: &mut Vec<Finding>,
) {
    for inner in std::iter::once(body).chain(owned_nodes(body, FUNCTION_KINDS)) {
        if inner.kind() == "call_expression"
            && !seen.contains(&inner.start_byte())
            && is_event_side_effect(parsed, inner, user_variables)
        {
            seen.insert(inner.start_byte());
            findings.push(finding(parsed, inner, Severity::Error, WAITFOR_EVENT_MESSAGE));
        }
    }
}

fn waitfor_side_effect_findings(parsed: &ParsedFile, findings: &mut Vec<Finding>) {
    if !parsed.text.contains("waitFor") || (!parsed.text.contains("fireEvent") && !parsed.text.contains("userEvent")) {
        return;
    }
    let mut user_variables = None;
    let mut seen = FxHashSet::default();
    for call in parsed.nodes_of(&["call_expression"]) {
        let Some(body) = waitfor_body(parsed, call) else {
            continue;
        };
        if user_variables.is_none() {
            user_variables = Some(user_event_bindings(parsed));
        }
        callback_events(
            parsed,
            body,
            user_variables.as_ref().expect("initialized user variables"),
            &mut seen,
            findings,
        );
    }
}

fn is_whole_dom_target(parsed: &ParsedFile, node: Option<Node<'_>>) -> bool {
    let Some(expression) = unwrap(node) else {
        return false;
    };
    match expression.kind() {
        "identifier" => matches!(parsed.node_text(expression), "container" | "baseElement"),
        "member_expression" => matches!(
            parsed.text_of(expression.child_by_field_name("property")),
            Some("container" | "baseElement")
        ),
        "call_expression" => {
            let callee = callee_of(&parsed.text, expression);
            callee == "asFragment" || callee.ends_with(".asFragment")
        }
        _ => false,
    }
}

fn snapshot_findings(parsed: &ParsedFile, findings: &mut Vec<Finding>) {
    if !parsed.text.contains("toMatchSnapshot") && !parsed.text.contains("toMatchInlineSnapshot") {
        return;
    }
    for call in parsed.nodes_of(&["call_expression"]) {
        let Some(function) = call.child_by_field_name("function") else {
            continue;
        };
        if function.kind() != "member_expression"
            || !matches!(
                parsed.text_of(function.child_by_field_name("property")),
                Some("toMatchSnapshot" | "toMatchInlineSnapshot")
            )
        {
            continue;
        }
        let Some(expect_call) = unwrap(function.child_by_field_name("object")) else {
            continue;
        };
        if expect_call.kind() != "call_expression"
            || !matches!(callee_of(&parsed.text, expect_call).as_ref(), "expect" | "expect.soft")
        {
            continue;
        }
        let Some(arguments) = expect_call.child_by_field_name("arguments") else {
            continue;
        };
        if arguments.named_child_count() > 0 && is_whole_dom_target(parsed, arguments.named_child(0)) {
            findings.push(finding(parsed, call, Severity::Warning, SNAPSHOT_MESSAGE));
        }
    }
}

fn needs_check(parsed: &ParsedFile) -> bool {
    let has_rtl = parsed.text.contains("@testing-library/")
        || (parsed.language == Language::Tsx && RTL_MARKERS.iter().any(|marker| parsed.text.contains(marker)));
    parsed.is_test && parsed.language.is_script() && has_rtl
}

pub(super) fn run(parsed: &ParsedFile) -> Vec<Finding> {
    if !needs_check(parsed) {
        return Vec::new();
    }
    let mut findings = Vec::new();
    dom_call_findings(parsed, &mut findings);
    container_property_findings(parsed, &mut findings);
    waitfor_side_effect_findings(parsed, &mut findings);
    snapshot_findings(parsed, &mut findings);
    findings.sort_by_key(|finding| finding.line);
    findings
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::checks::testing::suite_b::test_support::{lines, parse};

    #[test]
    fn flags_fragile_dom_queries_and_allows_accessible_queries() {
        let source = concat!(
            "import { render, screen } from '@testing-library/react';\n",
            "test('renders button', () => {\n",
            "  const { container } = render(<App />);\n",
            "  const a = container.querySelector('.btn');\n",
            "  const b = container.querySelectorAll('li');\n",
            "  const c = document.getElementsByClassName('item');\n",
            "  const d = container.firstChild;\n",
            "  const e = container.children[0];\n",
            "  const ok = screen.getByRole('button', { name: 'Save' });\n",
            "  expect([a, b, c, d, e, ok]).toBeDefined();\n",
            "});\n",
        );
        let parsed = parse("src/Button.test.tsx", source, Language::Tsx);
        let findings = run(&parsed);
        assert_eq!(
            lines(&findings),
            [
                (4, "warning"),
                (5, "warning"),
                (6, "warning"),
                (7, "warning"),
                (8, "warning")
            ]
        );
        assert!(findings.iter().all(|finding| finding.check_id == "TEST-8"));
    }

    #[test]
    fn flags_event_side_effects_inside_waitfor() {
        let source = concat!(
            "import { fireEvent, render, screen, waitFor } from '@testing-library/react';\n",
            "import userEvent from '@testing-library/user-event';\n",
            "let sharedUser: ReturnType<typeof userEvent.setup>;\n",
            "beforeEach(() => { sharedUser = userEvent.setup(); });\n",
            "test('submits', async () => {\n",
            "  const user = userEvent.setup();\n",
            "  const fake = { click: () => undefined };\n",
            "  await user.click(screen.getByRole('button'));\n",
            "  await waitFor(async () => {\n",
            "    fireEvent.click(screen.getByRole('button'));\n",
            "    await userEvent.type(screen.getByLabelText('Name'), 'Ada');\n",
            "    await user.keyboard('{Enter}');\n",
            "    await sharedUser.selectOptions(screen.getByRole('combobox'), 'a');\n",
            "    fake.click();\n",
            "    expect(screen.getByText('Saved')).toBeVisible();\n",
            "  });\n",
            "});\n",
        );
        let parsed = parse("src/Button.test.tsx", source, Language::Tsx);
        assert_eq!(
            lines(&run(&parsed)),
            [(10, "error"), (11, "error"), (12, "error"), (13, "error")]
        );
    }

    #[test]
    fn flags_only_whole_dom_snapshots() {
        let source = concat!(
            "import { render } from '@testing-library/react';\n",
            "test('snapshots', () => {\n",
            "  const { container, baseElement, asFragment } = render(<App />);\n",
            "  expect(container).toMatchSnapshot();\n",
            "  expect(baseElement).toMatchInlineSnapshot();\n",
            "  expect(asFragment()).toMatchSnapshot();\n",
            "  expect(asFragment()).toMatchInlineSnapshot();\n",
            "  expect({ ok: true }).toMatchSnapshot();\n",
            "});\n",
        );
        let parsed = parse("src/Button.test.tsx", source, Language::Tsx);
        assert_eq!(
            lines(&run(&parsed)),
            [(4, "warning"), (5, "warning"), (6, "warning"), (7, "warning")]
        );
    }

    #[test]
    fn skips_non_tests_and_tests_without_testing_library() {
        let rtl_source = concat!(
            "import { render } from '@testing-library/react';\n",
            "const { container } = render(<App />);\n",
            "expect(container).toMatchSnapshot();\n",
        );
        let parsed = parse("src/Button.tsx", rtl_source, Language::Tsx);
        assert!(run(&parsed).is_empty());

        let plain = "test('dom helper', () => {\n  const el = document.querySelector('.box');\n});\n";
        let parsed = parse("src/dom.test.ts", plain, Language::TypeScript);
        assert!(run(&parsed).is_empty());
    }

    #[test]
    fn skips_deferred_arrows_but_flags_direct_and_extended_events() {
        let source = concat!(
            "import { fireEvent, screen, waitFor } from '@testing-library/react';\n",
            "import userEvent from '@testing-library/user-event';\n",
            "test('events', async () => {\n",
            "  const user = userEvent.setup();\n",
            "  await waitFor(async () => {\n",
            "    fireEvent(screen.getByRole('button'), new MouseEvent('click'));\n",
            "    await user.hover(screen.getByRole('button'));\n",
            "    await user.paste('hello');\n",
            "    const deferred = () => fireEvent.click(screen.getByRole('button'));\n",
            "    expect(deferred).toBeDefined();\n",
            "  });\n",
            "});\n",
        );
        let parsed = parse("src/Button.test.tsx", source, Language::Tsx);
        assert_eq!(lines(&run(&parsed)), [(6, "error"), (7, "error"), (8, "error")]);
    }
}
