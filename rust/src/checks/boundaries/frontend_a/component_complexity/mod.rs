mod rules;
use super::common::{
    LazySet, NodeMap, SCRIPT_FN_KINDS, SCRIPT_LANGUAGES_SET, ScriptContext, TS_LANGUAGES, callee_text, check_finding,
    enclosing_body_function, is_eligible, lazy_set, non_comment_children, text_of,
};
use crate::checks::definitions::{CheckLanguages, FileCheck};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::parsing::{JSX_KINDS, owned_nodes};
use crate::syntax::{FUNCTION_KINDS, ParsedFile, named_children};
use rules::{boolean_props_findings, nested_jsx_ternary_findings, state_soup_findings};
use rustc_hash::FxHashMap;
use tree_sitter::Node;
const CHECK_ID: &str = "STR-18";
const STATE_WARNING_THRESHOLD: usize = 5;
const STATE_ERROR_THRESHOLD: usize = 7;
const BOOL_PROPS_WARNING_THRESHOLD: usize = 4;
const BOOL_PROPS_ERROR_THRESHOLD: usize = 6;
const MIN_NESTED_TERNARIES: usize = 2;
const STATE_FIX: &str =
    "consolidate related state into useReducer, a single discriminated-union state object, or a form library";

const TERNARY_FIX: &str = "extract conditional JSX into early returns or a helper";
const BOOL_PROPS_FIX: &str = "boolean prop explosion creates invalid state combinations; replace mutually exclusive flags with a discriminated union 'variant' prop";

static USE_STATE_CALLEES: LazySet = lazy_set!("useState React.useState");
static BOOL_UNION_PARTS: LazySet = lazy_set!("boolean undefined");
pub const CHECK: FileCheck = FileCheck {
    check_id: CHECK_ID,
    title: "React Component State Soup, Nested JSX Ternaries, and Boolean Prop Explosion",
    summary: concat!(
        "PascalCase React components or custom use* hooks with 5+ (warning) or 7+ (error) direct useState / React.useState calls, nested ternary expressions whose branches contain JSX, and *Props interfaces or object type aliases with 4+ (warning) or ",
        "6+ (error) optional boolean props in JS/TS/JSX/TSX. Tests and .d.ts are exempt.",
    ),
    languages: CheckLanguages::ScriptOnly,
    run: check_component_complexity,
};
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
#[cfg(test)]
mod tests {
    use super::*;
    use crate::checks::boundaries::frontend_a::common::tests::{E, W, lines, parse};
    use crate::checks::boundaries::frontend_a::common::{test_cases, test_empty_cases};
    use crate::syntax::Language;

    fn run(source: &str) -> Vec<Finding> {
        check_component_complexity(&parse("src/Profile.tsx", Language::Tsx, source))
    }
    test_cases! {
    source, findings;
        flags_component_and_hook_use_state_thresholds => (|source: &str| run(source), concat!(
            "import React, { memo, useState } from 'react';\nexport function SmallComponent() {\n  const [a] = useState(1); const [b] = useState(2); const [c] = useState(3); const [d] = useState(4);\n  return <div>{a + b + c + d}</div>;\n}\nexport const MediumFor",
            "m = memo(() => {\n  const [a] = useState<number>(1); const [b] = React.useState(2); const [c] = useState(3);\n  const [d] = useState(4); const [e] = useState(5);\n  return <div>{a + b + c + d + e}</div>;\n});\nexport function useBigWizard() {\n  cons",
            "t [a] = useState(1); const [b] = useState(2); const [c] = useState(3); const [d] = useState(4);\n  const [e] = useState(5); const [f] = useState(6); const [g] = React.useState(7);\n  return [a, b, c, d, e, f, g];\n}\n",
            ), [(6, W), (11, E)], {
            assert!(findings.iter().all(|finding| finding.check_id == CHECK_ID));
            assert!(findings[0].message.contains("'MediumForm' has 5 useState calls"));
        }),
        flags_nested_jsx_ternaries_and_allows_flat_or_non_jsx_ternaries => (|source: &str| run(source), concat!(
            "export function View({ a, b }: { a: boolean; b: boolean }) {\n  const nested = a ? (b ? <span /> : <div />) : <p />;\n  const chained = a ? <span /> : b ? <div /> : <p />;\n  const fragment = a ? (b ? <></> : null) : <p />;\n  const flat = a ? <span ",
            "className={b ? 'on' : 'off'} /> : <p />;\n  const plain = a ? (b ? 'x' : 'y') : 'z';\n  const callback = a ? <List render={() => (b ? <span /> : <div />)} /> : <p />;\n  return <div>{nested}{chained}{fragment}{flat}{plain}{callback}</div>;\n}\n",
            ), [(2, W), (3, W), (4, W)]),
        checks_default_hoc_and_ignores_callbacks_in_nested_ternaries => (|source: &str| run(source), concat!(
            "import { memo, useState } from 'react';\nexport default memo(({ a, b }: { a: boolean; b: boolean }) => {\n  const [s1] = useState(1); const [s2] = useState(2); const [s3] = useState(3);\n  const [s4] = useState(4); const [s5] = useState(5);\n  const ",
            "fn = a ? (b ? () => <span /> : () => <div />) : null;\n  return <div>{s1 + s2 + s3 + s4 + s5}{fn?.()}</div>;\n});\nexport const useNested = () => useState(useState(useState(useState(useState(0)))));\n",
            ), [(2, W), (8, W)], {
            assert!(findings[0].message.contains("<default export>"));
        }),
        flags_boolean_prop_explosion_on_props_interfaces_and_types => (|source: &str| run(source), concat!(
            "interface SmallProps { a?: boolean; b?: boolean; c?: boolean; req: boolean; label?: string; }\ninterface FeatureFlags { a?: boolean; b?: boolean; c?: boolean; d?: boolean; e?: boolean; f?: boolean; }\ninterface ButtonProps {\n  primary?: boolean;\n  ",
            "secondary?: boolean | undefined;\n  ghost?: undefined | boolean;\n  danger?: boolean;\n  disabled: boolean;\n}\ntype ModalProps = {\n  a?: boolean; b?: boolean; c?: boolean; d?: boolean; e?: boolean; f?: boolean | undefined;\n};\n",
            ), [(3, W), (10, E)], {
            assert!(
                        findings
                            .iter()
                            .all(|finding| finding.message.contains("boolean prop explosion"))
                    );
        }),
    }

    test_empty_cases! {
        does_not_count_nested_function_state_or_non_component_helpers => (|source: &str| run(source), concat!(
            "import { useState } from 'react';\nexport function Outer() {\n  const [a] = useState(1); const [b] = useState(2); const [c] = useState(3);\n  function Inner() {\n    const [d] = useState(4); const [e] = useState(5); const [f] = useState(6);\n    retu",
            "rn <div>{d + e + f}</div>;\n  }\n  return <Inner />;\n}\nfunction helperFactory() {\n  const [a] = useState(1); const [b] = useState(2); const [c] = useState(3); const [d] = useState(4);\n  const [e] = useState(5); const [f] = useState(6); const [g] ",
            "= useState(7);\n  return [a, b, c, d, e, f, g];\n}\n",
            )),
    }

    #[test]
    fn exempts_test_files_and_declaration_files() {
        let source = "export function Panel({ a, b }: { a: boolean; b: boolean }) {\n  return a ? (b ? <span /> : <div />) : <p />;\n}\n";
        assert!(check_component_complexity(&parse("src/Panel.test.tsx", Language::Tsx, source)).is_empty());
        assert!(check_component_complexity(&parse("src/Panel.d.ts", Language::TypeScript, source)).is_empty());
    }
}
