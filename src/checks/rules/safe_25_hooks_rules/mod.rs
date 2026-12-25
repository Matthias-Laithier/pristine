mod rules;
use crate::checks::boundaries::frontend_a::common::{
    LazySet, SCRIPT_FN_KINDS, SCRIPT_LANGUAGES_SET, ScriptContext, callee_text, check_finding, has_hook_token,
    is_eligible, is_hook_name, lazy_set,
};
use crate::checks::definitions::{CheckLanguages, FileCheck, FileVisitor, FindingScope, NodeVisitor, VisitorFileCheck};
#[cfg(test)]
use crate::checks::rules::RustCoverage;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::fields::{FieldIds, child_by_field_id, field_ids};
use crate::syntax::{FUNCTION_KINDS, Language, ParsedFile, kind_name, named_children};
use rules::{check_hooks_rules, classify_hook_call, hook_callee, start_visitor, visitor_kinds};
use rustc_hash::FxHashMap;
use std::borrow::Cow;
use std::num::NonZeroU16;
use std::sync::OnceLock;
use tree_sitter::Node;

const CHECK_ID: &str = "SAFE-25";

const SHORT_CIRCUIT_OPERATORS: &[&str] = &["&&", "||", "??"];
const HOOK_FIX: &str =
    "call React hooks unconditionally at the top level of a component or custom hook before any early return";

static BUILTIN_HOOKS: LazySet = lazy_set!(
    "useState useReducer useRef useMemo useCallback useContext useSyncExternalStore useTransition useDeferredValue useId useImperativeHandle useOptimistic useActionState useFormStatus useDebugValue useInsertionEffect useEffect useLayoutEffect"
);
static BRANCH_OR_LOOP_KINDS: LazySet = lazy_set!(
    "if_statement ternary_expression switch_statement for_statement for_in_statement while_statement do_statement catch_clause"
);
pub const CHECK: VisitorFileCheck = VisitorFileCheck {
    check: FileCheck {
        check_id: CHECK_ID,
        anchor: FindingScope::Line,
        title: "React Rules of Hooks",
        summary: "React hook calls inside conditionals, loops, catch clauses, logical/nullish short-circuits, nested callbacks, or after an early return/throw in a component (including memo/forwardRef/default export) or custom use* hook in JS/TS/JSX/TSX.",
        languages: CheckLanguages::ScriptOnly,
        run: check_hooks_rules,
    },
    visitor: NodeVisitor::Stateful {
        kinds: visitor_kinds,
        start: start_visitor,
    },
};

#[cfg(test)]
pub const RUST_COVERAGE: Option<RustCoverage> = None;

fn handler_field_id(language: Language) -> Option<NonZeroU16> {
    static IDS: OnceLock<[Option<NonZeroU16>; 5]> = OnceLock::new();
    let table = IDS.get_or_init(|| {
        [
            Language::Python.ts_language().field_id_for_name("handler"),
            Language::TypeScript.ts_language().field_id_for_name("handler"),
            Language::Tsx.ts_language().field_id_for_name("handler"),
            Language::JavaScript.ts_language().field_id_for_name("handler"),
            Language::Rust.ts_language().field_id_for_name("handler"),
        ]
    });
    table[language as usize]
}

struct HooksVisitor<'a> {
    fields: &'static FieldIds,
    candidates: Vec<(Node<'a>, Cow<'a, str>)>,
}

impl<'a> FileVisitor<'a> for HooksVisitor<'a> {
    fn visit(&mut self, parsed: &'a ParsedFile, node: Node<'a>) {
        if let Some(hook) = hook_callee(parsed, node, self.fields) {
            self.candidates.push((node, hook));
        }
    }

    fn finish(self: Box<Self>, parsed: &'a ParsedFile, out: &mut Vec<Finding>) {
        if self.candidates.is_empty() {
            return;
        }
        let context = ScriptContext::new(parsed);
        let mut exit_cache = FxHashMap::default();
        for (node, hook) in self.candidates {
            if let Some(finding) = classify_hook_call(&context, parsed, node, &hook, self.fields, &mut exit_cache) {
                out.push(finding);
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::checks::boundaries::frontend_a::common::tests::{E, lines, parse};
    use crate::checks::boundaries::frontend_a::common::{test_cases, test_empty_cases};
    use crate::syntax::Language;

    fn run(path: &str, source: &str) -> Vec<Finding> {
        check_hooks_rules(&parse(path, Language::Tsx, source))
    }
    test_cases! {
    source, findings;
        flags_conditional_loop_and_post_return_react_hooks => (|source: &str| run("Widget.tsx", source), concat!(
            "import { useMemo, useState } from 'react';\nexport function Widget({ ready }: { ready: boolean }) {\n  if (ready) {\n    useState(0);\n  }\n  if (!ready) {\n    return null;\n  }\n  const value = useMemo(() => 1, []);\n  return <div>{value}</div>;\n}",
            "\nexport function Clean({ ready }: { ready: boolean }) {\n  const [count] = useState(0);\n  const theme = useTheme() ? 'dark' : 'light';\n  if (!ready) {\n    return null;\n  }\n  return <div>{count}{theme}</div>;\n}\n",
            ), [(4, E), (9, E)], {
            assert!(findings[0].message.contains("conditionally or in a loop"));
            assert!(findings[1].message.contains("after an early return or throw"));
        }),
        flags_hooks_in_forward_ref_memo_callbacks_and_nullish_coalescing => (|source: &str| run("Card.tsx", source), concat!(
            "import React, { forwardRef, memo, useState } from 'react';\nexport const Card = memo(forwardRef(({ cached }: { cached?: number }, _ref) => {\n  const val = cached ?? useState(0);\n  const onClick = () => {\n    useState(1);\n  };\n  if (!val) throw n",
            "ew Error('missing');\n  const [late] = useState(2);\n  return <button type='button' onClick={onClick}>{late}</button>;\n}));\n",
            ), [(3, E), (5, E), (8, E)], {
            assert!(findings[1].message.contains("inside a nested callback or helper"));
        }),
        handles_hoisted_components_helpers_expr_arrows_default_hoc_and_caught_throws => (|source: &str| run("Edge.tsx", source), concat!(
            "import { memo, useState } from 'react';\nexport default memo(({ ok }: { ok: boolean }) => {\n  try { if (!ok) throw new Error('local'); } catch {}\n  const [count] = useState(0);\n  function badHelper() { return useState(1); }\n  if (!ok) return <div",
            " onClick={badHelper}>{count}</div>;\n  return <HoistedChild />;\n  function HoistedChild() {\n    const [inner] = useState(2);\n    return <span>{inner}</span>;\n  }\n});\nexport const useCond = (ok: boolean) => ok && useState(0);\nexport function Re",
            "throw({ ok }: { ok: boolean }) {\n  try { if (!ok) throw new Error('x'); } catch (e) { throw e; }\n  const [late] = useState(0);\n  return <div>{late}</div>;\n}\n",
            ), [(5, E), (13, E), (16, E)]),
    }

    #[test]
    fn ignores_hooks_in_plain_helpers_and_unconditional_calls() {
        let source = "import { useEffect, useState } from 'react';\nexport function useCounter() {\n  const [count] = useState(0);\n  useEffect(() => {}, [count]);\n  return [count];\n}\nexport function helperFactory() {\n  return useState(1);\n}\n";
        assert!(run("counter.tsx", source).is_empty());
    }
    test_empty_cases! {
        ignores_non_react_qualified_hooks => (|source: &str| run("Panel.tsx", source), "export function Panel({ store }: { store: Store }) {\n  return <div onClick={() => store.useState(1)} />;\n}\n"),
    }
}
