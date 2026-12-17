//! STR-18: React state soup, nested JSX ternaries, and boolean prop explosion.

use rustc_hash::FxHashMap;
use tree_sitter::Node;

use super::common::{
    SCRIPT_FN_KINDS, SCRIPT_LANGUAGES_SET, ScriptContext, TS_LANGUAGES, callee_text, enclosing_body_function,
    is_eligible, non_comment_children, text_of,
};
use crate::checks::definitions::{CheckLanguages, FileCheck};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::parsing::{JSX_KINDS, owned_nodes};
use crate::syntax::{FUNCTION_KINDS, ParsedFile, line_of, named_children};

const CHECK_ID: &str = "STR-18";
const STATE_WARNING_THRESHOLD: usize = 5;
const STATE_ERROR_THRESHOLD: usize = 7;
const BOOL_PROPS_WARNING_THRESHOLD: usize = 4;
const BOOL_PROPS_ERROR_THRESHOLD: usize = 6;
const MIN_NESTED_TERNARIES: usize = 2;
const USE_STATE_CALLEES: &[&str] = &["useState", "React.useState"];
const BOOL_UNION_PARTS: &[&str] = &["boolean", "undefined"];
const STATE_FIX: &str =
    "consolidate related state into useReducer, a single discriminated-union state object, or a form library";
const TERNARY_FIX: &str = "extract conditional JSX into early returns or a helper";
const BOOL_PROPS_FIX: &str = "boolean prop explosion creates invalid state combinations; replace mutually exclusive flags with a discriminated union 'variant' prop";

fn state_soup_findings<'a>(parsed: &'a ParsedFile, context: &ScriptContext<'a>) -> Vec<Finding> {
    let mut counts: FxHashMap<usize, usize> = FxHashMap::default();
    let mut functions: FxHashMap<usize, Node<'_>> = FxHashMap::default();
    let mut order: Vec<usize> = Vec::new();
    for call in parsed.nodes_of(&["call_expression"]) {
        if !USE_STATE_CALLEES.contains(&callee_text(parsed, call).as_ref()) {
            continue;
        }
        let Some(function) = enclosing_body_function(call) else {
            continue;
        };
        if !SCRIPT_FN_KINDS.contains(&function.kind()) {
            continue;
        }
        let id = function.id();
        let count = counts.entry(id).or_insert_with(|| {
            order.push(id);
            0
        });
        *count += 1;
        functions.insert(id, function);
    }
    let mut findings = Vec::new();
    for id in order {
        let count = counts[&id];
        if count < STATE_WARNING_THRESHOLD {
            continue;
        }
        let function = functions[&id];
        let role = context.scope_role(function, false);
        let Some(label) = role.label else {
            continue;
        };
        let severity = if count >= STATE_ERROR_THRESHOLD {
            Severity::Error
        } else {
            Severity::Warning
        };
        findings.push(Finding::code(
            parsed.path.clone(),
            line_of(function),
            CHECK_ID,
            severity,
            format!("component or hook '{label}' has {count} useState calls; {STATE_FIX}"),
        ));
    }
    findings
}

fn has_ternary_ancestor(node: Node<'_>) -> bool {
    let mut holder = node.parent();
    while let Some(current) = holder {
        if FUNCTION_KINDS.contains(&current.kind()) {
            return false;
        }
        if current.kind() == "ternary_expression" {
            return true;
        }
        holder = current.parent();
    }
    false
}

fn branch_has_jsx(branch: Option<Node<'_>>) -> bool {
    let Some(branch) = branch else {
        return false;
    };
    if FUNCTION_KINDS.contains(&branch.kind()) {
        return false;
    }
    JSX_KINDS.contains(&branch.kind())
        || owned_nodes(branch, FUNCTION_KINDS)
            .iter()
            .any(|node| JSX_KINDS.contains(&node.kind()))
}

fn nested_jsx_ternary_findings(parsed: &ParsedFile) -> Vec<Finding> {
    let ternaries = parsed.nodes_of(&["ternary_expression"]);
    if ternaries.len() < MIN_NESTED_TERNARIES {
        return Vec::new();
    }
    let mut findings = Vec::new();
    for ternary in ternaries {
        if !has_ternary_ancestor(ternary) {
            continue;
        }
        let consequence = ternary.child_by_field_name("consequence");
        let alternative = ternary.child_by_field_name("alternative");
        if branch_has_jsx(consequence) || branch_has_jsx(alternative) {
            findings.push(Finding::code(
                parsed.path.clone(),
                line_of(ternary),
                CHECK_ID,
                Severity::Warning,
                format!("nested JSX ternary expression; {TERNARY_FIX}"),
            ));
        }
    }
    findings
}

fn is_optional_boolean_prop(parsed: &ParsedFile, prop: Node<'_>) -> bool {
    let mut cursor = prop.walk();
    if !prop.children(&mut cursor).any(|child| child.kind() == "?") {
        return false;
    }
    let Some(annotation) = prop.child_by_field_name("type") else {
        return false;
    };
    if annotation.named_child_count() != 1 {
        return false;
    }
    let Some(ty) = annotation.named_child(0) else {
        return false;
    };
    if ty.kind() == "predefined_type" {
        return parsed.node_text(ty) == "boolean";
    }
    if ty.kind() != "union_type" {
        return false;
    }
    let parts: Vec<&str> = non_comment_children(ty)
        .into_iter()
        .map(|child| parsed.node_text(child))
        .collect();
    parts.contains(&"boolean") && parts.iter().all(|part| BOOL_UNION_PARTS.contains(part))
}

type PropsTarget<'a> = (Node<'a>, &'a str, Node<'a>);

fn props_targets<'a>(parsed: &'a ParsedFile) -> Vec<PropsTarget<'a>> {
    let mut targets = Vec::new();
    for decl in parsed.nodes_of(&["interface_declaration"]) {
        let name = text_of(parsed, decl.child_by_field_name("name"));
        if name.ends_with("Props")
            && let Some(body) = decl.child_by_field_name("body")
        {
            targets.push((decl, name, body));
        }
    }
    for decl in parsed.nodes_of(&["type_alias_declaration"]) {
        let name = text_of(parsed, decl.child_by_field_name("name"));
        if !name.ends_with("Props") {
            continue;
        }
        if let Some(value) = decl.child_by_field_name("value")
            && value.kind() == "object_type"
        {
            targets.push((decl, name, value));
        }
    }
    targets
}

fn boolean_props_findings(parsed: &ParsedFile) -> Vec<Finding> {
    let mut findings = Vec::new();
    for (decl, name, body) in props_targets(parsed) {
        let count = named_children(body)
            .into_iter()
            .filter(|child| child.kind() == "property_signature" && is_optional_boolean_prop(parsed, *child))
            .count();
        if count < BOOL_PROPS_WARNING_THRESHOLD {
            continue;
        }
        let severity = if count >= BOOL_PROPS_ERROR_THRESHOLD {
            Severity::Error
        } else {
            Severity::Warning
        };
        findings.push(Finding::code(
            parsed.path.clone(),
            line_of(decl),
            CHECK_ID,
            severity,
            format!("'{name}' declares {count} optional boolean props; {BOOL_PROPS_FIX}"),
        ));
    }
    findings
}

pub fn check_component_complexity(parsed: &ParsedFile) -> Vec<Finding> {
    if !is_eligible(parsed, SCRIPT_LANGUAGES_SET, true) {
        return Vec::new();
    }
    let context = ScriptContext::new(parsed);
    let text = &parsed.text;
    let mut findings = Vec::new();
    if text.matches("useState").count() >= STATE_WARNING_THRESHOLD {
        findings.extend(state_soup_findings(parsed, &context));
    }
    if text.contains('<') && text.matches('?').count() >= MIN_NESTED_TERNARIES && context.has_jsx() {
        findings.extend(nested_jsx_ternary_findings(parsed));
    }
    if TS_LANGUAGES.contains(&parsed.language) && text.contains("Props") && text.contains("boolean") {
        findings.extend(boolean_props_findings(parsed));
    }
    if findings.len() > 1 {
        findings.sort_by_key(|finding| finding.line);
    }
    findings
}

pub const CHECK: FileCheck = FileCheck {
    check_id: CHECK_ID,
    title: "React Component State Soup, Nested JSX Ternaries, and Boolean Prop Explosion",
    summary: "PascalCase React components or custom use* hooks with 5+ (warning) or 7+ (error) direct useState / React.useState calls, nested ternary expressions whose branches contain JSX, and *Props interfaces or object type aliases with 4+ (warning) or 6+ (error) optional boolean props in JS/TS/JSX/TSX. Tests and .d.ts are exempt.",
    languages: CheckLanguages::ScriptOnly,
    run: check_component_complexity,
};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::checks::boundaries::frontend_a::common::tests::parse;
    use crate::syntax::Language;

    fn run(source: &str) -> Vec<Finding> {
        check_component_complexity(&parse("src/Profile.tsx", Language::Tsx, source))
    }

    fn lines_and_severities(findings: &[Finding]) -> Vec<(usize, Severity)> {
        findings
            .iter()
            .map(|finding| (finding.line, finding.severity))
            .collect()
    }

    #[test]
    fn flags_component_and_hook_use_state_thresholds() {
        let source = "import React, { memo, useState } from 'react';\nexport function SmallComponent() {\n  const [a] = useState(1); const [b] = useState(2); const [c] = useState(3); const [d] = useState(4);\n  return <div>{a + b + c + d}</div>;\n}\nexport const MediumForm = memo(() => {\n  const [a] = useState<number>(1); const [b] = React.useState(2); const [c] = useState(3);\n  const [d] = useState(4); const [e] = useState(5);\n  return <div>{a + b + c + d + e}</div>;\n});\nexport function useBigWizard() {\n  const [a] = useState(1); const [b] = useState(2); const [c] = useState(3); const [d] = useState(4);\n  const [e] = useState(5); const [f] = useState(6); const [g] = React.useState(7);\n  return [a, b, c, d, e, f, g];\n}\n";
        let findings = run(source);
        assert_eq!(
            lines_and_severities(&findings),
            [(6, Severity::Warning), (11, Severity::Error)]
        );
        assert!(findings.iter().all(|finding| finding.check_id == CHECK_ID));
        assert!(findings[0].message.contains("'MediumForm' has 5 useState calls"));
    }

    #[test]
    fn does_not_count_nested_function_state_or_non_component_helpers() {
        let source = "import { useState } from 'react';\nexport function Outer() {\n  const [a] = useState(1); const [b] = useState(2); const [c] = useState(3);\n  function Inner() {\n    const [d] = useState(4); const [e] = useState(5); const [f] = useState(6);\n    return <div>{d + e + f}</div>;\n  }\n  return <Inner />;\n}\nfunction helperFactory() {\n  const [a] = useState(1); const [b] = useState(2); const [c] = useState(3); const [d] = useState(4);\n  const [e] = useState(5); const [f] = useState(6); const [g] = useState(7);\n  return [a, b, c, d, e, f, g];\n}\n";
        assert!(run(source).is_empty());
    }

    #[test]
    fn flags_nested_jsx_ternaries_and_allows_flat_or_non_jsx_ternaries() {
        let source = "export function View({ a, b }: { a: boolean; b: boolean }) {\n  const nested = a ? (b ? <span /> : <div />) : <p />;\n  const chained = a ? <span /> : b ? <div /> : <p />;\n  const fragment = a ? (b ? <></> : null) : <p />;\n  const flat = a ? <span className={b ? 'on' : 'off'} /> : <p />;\n  const plain = a ? (b ? 'x' : 'y') : 'z';\n  const callback = a ? <List render={() => (b ? <span /> : <div />)} /> : <p />;\n  return <div>{nested}{chained}{fragment}{flat}{plain}{callback}</div>;\n}\n";
        assert_eq!(
            lines_and_severities(&run(source)),
            [(2, Severity::Warning), (3, Severity::Warning), (4, Severity::Warning),]
        );
    }

    #[test]
    fn exempts_test_files_and_declaration_files() {
        let source = "export function Panel({ a, b }: { a: boolean; b: boolean }) {\n  return a ? (b ? <span /> : <div />) : <p />;\n}\n";
        assert!(check_component_complexity(&parse("src/Panel.test.tsx", Language::Tsx, source)).is_empty());
        assert!(check_component_complexity(&parse("src/Panel.d.ts", Language::TypeScript, source)).is_empty());
    }

    #[test]
    fn checks_default_hoc_and_ignores_callbacks_in_nested_ternaries() {
        let source = "import { memo, useState } from 'react';\nexport default memo(({ a, b }: { a: boolean; b: boolean }) => {\n  const [s1] = useState(1); const [s2] = useState(2); const [s3] = useState(3);\n  const [s4] = useState(4); const [s5] = useState(5);\n  const fn = a ? (b ? () => <span /> : () => <div />) : null;\n  return <div>{s1 + s2 + s3 + s4 + s5}{fn?.()}</div>;\n});\nexport const useNested = () => useState(useState(useState(useState(useState(0)))));\n";
        let findings = run(source);
        assert_eq!(
            lines_and_severities(&findings),
            [(2, Severity::Warning), (8, Severity::Warning)]
        );
        assert!(findings[0].message.contains("<default export>"));
    }

    #[test]
    fn flags_boolean_prop_explosion_on_props_interfaces_and_types() {
        let source = "interface SmallProps { a?: boolean; b?: boolean; c?: boolean; req: boolean; label?: string; }\ninterface FeatureFlags { a?: boolean; b?: boolean; c?: boolean; d?: boolean; e?: boolean; f?: boolean; }\ninterface ButtonProps {\n  primary?: boolean;\n  secondary?: boolean | undefined;\n  ghost?: undefined | boolean;\n  danger?: boolean;\n  disabled: boolean;\n}\ntype ModalProps = {\n  a?: boolean; b?: boolean; c?: boolean; d?: boolean; e?: boolean; f?: boolean | undefined;\n};\n";
        let findings = run(source);
        assert_eq!(
            lines_and_severities(&findings),
            [(3, Severity::Warning), (10, Severity::Error)]
        );
        assert!(
            findings
                .iter()
                .all(|finding| finding.message.contains("boolean prop explosion"))
        );
    }
}
