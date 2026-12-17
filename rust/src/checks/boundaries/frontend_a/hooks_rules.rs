//! SAFE-25: React rules of hooks.

use std::borrow::Cow;

use rustc_hash::FxHashMap;
use tree_sitter::Node;

use super::common::{
    SCRIPT_FN_KINDS, SCRIPT_LANGUAGES_SET, ScriptContext, callee_text, has_hook_token, is_eligible, is_hook_name,
};
use crate::checks::definitions::{CheckLanguages, FileCheck};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::{FUNCTION_KINDS, ParsedFile, line_of, named_children};

const CHECK_ID: &str = "SAFE-25";
const BUILTIN_HOOKS: &[&str] = &[
    "useState",
    "useReducer",
    "useRef",
    "useMemo",
    "useCallback",
    "useContext",
    "useSyncExternalStore",
    "useTransition",
    "useDeferredValue",
    "useId",
    "useImperativeHandle",
    "useOptimistic",
    "useActionState",
    "useFormStatus",
    "useDebugValue",
    "useInsertionEffect",
    "useEffect",
    "useLayoutEffect",
];
const BRANCH_OR_LOOP_KINDS: &[&str] = &[
    "if_statement",
    "ternary_expression",
    "switch_statement",
    "for_statement",
    "for_in_statement",
    "while_statement",
    "do_statement",
    "catch_clause",
];
const SHORT_CIRCUIT_OPERATORS: &[&str] = &["&&", "||", "??"];
const HOOK_FIX: &str =
    "call React hooks unconditionally at the top level of a component or custom hook before any early return";

type ExitCache = FxHashMap<usize, (usize, Option<usize>)>;

fn hook_callee<'a>(parsed: &'a ParsedFile, call: Node<'_>) -> Option<Cow<'a, str>> {
    let callee = callee_text(parsed, call);
    if !callee.contains('.') {
        return is_hook_name(&callee).then_some(callee);
    }
    let tail = callee.rsplit('.').next().unwrap_or("");
    (BUILTIN_HOOKS.contains(&tail) && callee.starts_with("React.")).then_some(callee)
}

fn is_short_circuit_rhs(parsed: &ParsedFile, holder: Node<'_>, call: Node<'_>) -> bool {
    if holder.kind() != "binary_expression" {
        return false;
    }
    let operator = parsed.text_of(holder.child_by_field_name("operator"));
    let right = holder.child_by_field_name("right");
    operator.is_some_and(|operator| SHORT_CIRCUIT_OPERATORS.contains(&operator))
        && right.is_some_and(|right| call.start_byte() >= right.start_byte())
}

fn is_in_unconditional_head(holder: Node<'_>, call: Node<'_>) -> bool {
    let head = match holder.kind() {
        "ternary_expression" | "if_statement" => holder.child_by_field_name("condition"),
        "switch_statement" => holder.child_by_field_name("value"),
        _ => None,
    };
    head.is_some_and(|head| head.start_byte() <= call.start_byte() && call.end_byte() <= head.end_byte())
}

fn exit_children(node: Node<'_>, in_caught_try: bool) -> Vec<(Node<'_>, bool)> {
    let mut children = named_children(node);
    children.reverse();
    if node.kind() != "try_statement" {
        return children.into_iter().map(|child| (child, in_caught_try)).collect();
    }
    let has_catch = node.child_by_field_name("handler").is_some();
    let try_body = node.child_by_field_name("body");
    children
        .into_iter()
        .map(|child| {
            let caught = in_caught_try || (has_catch && Some(child) == try_body);
            (child, caught)
        })
        .collect()
}

fn statement_exits(statement: Node<'_>) -> bool {
    let mut pending: Vec<(Node<'_>, bool)> = vec![(statement, false)];
    while let Some((current, in_caught_try)) = pending.pop() {
        if FUNCTION_KINDS.contains(&current.kind()) {
            continue;
        }
        if current.kind() == "return_statement" || (current.kind() == "throw_statement" && !in_caught_try) {
            return true;
        }
        if current.named_child_count() > 0 {
            pending.extend(exit_children(current, in_caught_try));
        }
    }
    false
}

fn is_after_exit(function: Node<'_>, body: Node<'_>, call: Node<'_>, exit_cache: &mut ExitCache) -> bool {
    if body.kind() != "statement_block" {
        return false;
    }
    let (checked, exit_byte) = exit_cache.get(&function.id()).copied().unwrap_or((0, None));
    if let Some(exit_byte) = exit_byte {
        return call.start_byte() > exit_byte;
    }
    let statements = named_children(body);
    for (index, statement) in statements.iter().enumerate().skip(checked) {
        if statement.end_byte() >= call.start_byte() {
            exit_cache.insert(function.id(), (index, None));
            return false;
        }
        if statement_exits(*statement) {
            exit_cache.insert(function.id(), (index + 1, Some(statement.end_byte())));
            return true;
        }
    }
    exit_cache.insert(function.id(), (statements.len(), None));
    false
}

fn is_component_or_hook<'a>(
    context: &ScriptContext<'a>,
    node: Node<'a>,
    role_cache: &mut FxHashMap<usize, bool>,
) -> bool {
    if let Some(found) = role_cache.get(&node.id()) {
        return *found;
    }
    let value = context.scope_role(node, false).label.is_some();
    role_cache.insert(node.id(), value);
    value
}

fn is_branch_holder(parsed: &ParsedFile, holder: Node<'_>, call: Node<'_>) -> bool {
    (BRANCH_OR_LOOP_KINDS.contains(&holder.kind()) && !is_in_unconditional_head(holder, call))
        || is_short_circuit_rhs(parsed, holder, call)
}

fn classify_hook_call<'a>(
    context: &ScriptContext<'a>,
    parsed: &'a ParsedFile,
    call: Node<'a>,
    hook: &str,
    role_cache: &mut FxHashMap<usize, bool>,
    exit_cache: &mut ExitCache,
) -> Option<Finding> {
    let mut in_nested = false;
    let mut in_branch = false;
    let mut previous = call;
    let mut holder = call.parent();
    while let Some(current) = holder {
        if SCRIPT_FN_KINDS.contains(&current.kind()) && is_component_or_hook(context, current, role_cache) {
            if current.child_by_field_name("body") != Some(previous) {
                return None;
            }
            let reason = if in_nested {
                "inside a nested callback or helper"
            } else if in_branch {
                "conditionally or in a loop"
            } else if is_after_exit(current, previous, call, exit_cache) {
                "after an early return or throw"
            } else {
                return None;
            };
            return Some(Finding::code(
                parsed.path.clone(),
                line_of(call),
                CHECK_ID,
                Severity::Error,
                format!("hook '{hook}' called {reason}; {HOOK_FIX}"),
            ));
        }
        if FUNCTION_KINDS.contains(&current.kind()) {
            in_nested = true;
        } else if !in_nested && is_branch_holder(parsed, current, call) {
            in_branch = true;
        }
        previous = current;
        holder = current.parent();
    }
    None
}

fn hook_findings<'a>(parsed: &'a ParsedFile, context: &ScriptContext<'a>) -> Vec<Finding> {
    let mut role_cache: FxHashMap<usize, bool> = FxHashMap::default();
    let mut exit_cache: ExitCache = FxHashMap::default();
    let mut findings = Vec::new();
    for call in parsed.nodes_of(&["call_expression"]) {
        let Some(hook) = hook_callee(parsed, call) else {
            continue;
        };
        if let Some(finding) = classify_hook_call(context, parsed, call, &hook, &mut role_cache, &mut exit_cache) {
            findings.push(finding);
        }
    }
    findings
}

pub fn check_hooks_rules(parsed: &ParsedFile) -> Vec<Finding> {
    if !is_eligible(parsed, SCRIPT_LANGUAGES_SET, false) || !has_hook_token(parsed) {
        return Vec::new();
    }
    hook_findings(parsed, &ScriptContext::new(parsed))
}

pub const CHECK: FileCheck = FileCheck {
    check_id: CHECK_ID,
    title: "React Rules of Hooks",
    summary: "React hook calls inside conditionals, loops, catch clauses, logical/nullish short-circuits, nested callbacks, or after an early return/throw in a component (including memo/forwardRef/default export) or custom use* hook in JS/TS/JSX/TSX.",
    languages: CheckLanguages::ScriptOnly,
    run: check_hooks_rules,
};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::checks::boundaries::frontend_a::common::tests::parse;
    use crate::syntax::Language;

    fn run(path: &str, source: &str) -> Vec<Finding> {
        check_hooks_rules(&parse(path, Language::Tsx, source))
    }

    fn lines(findings: &[Finding]) -> Vec<(usize, Severity)> {
        findings
            .iter()
            .map(|finding| (finding.line, finding.severity))
            .collect()
    }

    #[test]
    fn flags_conditional_loop_and_post_return_react_hooks() {
        let source = "import { useMemo, useState } from 'react';\nexport function Widget({ ready }: { ready: boolean }) {\n  if (ready) {\n    useState(0);\n  }\n  if (!ready) {\n    return null;\n  }\n  const value = useMemo(() => 1, []);\n  return <div>{value}</div>;\n}\nexport function Clean({ ready }: { ready: boolean }) {\n  const [count] = useState(0);\n  const theme = useTheme() ? 'dark' : 'light';\n  if (!ready) {\n    return null;\n  }\n  return <div>{count}{theme}</div>;\n}\n";
        let findings = run("Widget.tsx", source);
        assert_eq!(lines(&findings), [(4, Severity::Error), (9, Severity::Error)]);
        assert!(findings[0].message.contains("conditionally or in a loop"));
        assert!(findings[1].message.contains("after an early return or throw"));
    }

    #[test]
    fn flags_hooks_in_forward_ref_memo_callbacks_and_nullish_coalescing() {
        let source = "import React, { forwardRef, memo, useState } from 'react';\nexport const Card = memo(forwardRef(({ cached }: { cached?: number }, _ref) => {\n  const val = cached ?? useState(0);\n  const onClick = () => {\n    useState(1);\n  };\n  if (!val) throw new Error('missing');\n  const [late] = useState(2);\n  return <button type='button' onClick={onClick}>{late}</button>;\n}));\n";
        let findings = run("Card.tsx", source);
        assert_eq!(
            lines(&findings),
            [(3, Severity::Error), (5, Severity::Error), (8, Severity::Error),]
        );
        assert!(findings[1].message.contains("inside a nested callback or helper"));
    }

    #[test]
    fn handles_hoisted_components_helpers_expr_arrows_default_hoc_and_caught_throws() {
        let source = "import { memo, useState } from 'react';\nexport default memo(({ ok }: { ok: boolean }) => {\n  try { if (!ok) throw new Error('local'); } catch {}\n  const [count] = useState(0);\n  function badHelper() { return useState(1); }\n  if (!ok) return <div onClick={badHelper}>{count}</div>;\n  return <HoistedChild />;\n  function HoistedChild() {\n    const [inner] = useState(2);\n    return <span>{inner}</span>;\n  }\n});\nexport const useCond = (ok: boolean) => ok && useState(0);\nexport function Rethrow({ ok }: { ok: boolean }) {\n  try { if (!ok) throw new Error('x'); } catch (e) { throw e; }\n  const [late] = useState(0);\n  return <div>{late}</div>;\n}\n";
        assert_eq!(
            lines(&run("Edge.tsx", source)),
            [(5, Severity::Error), (13, Severity::Error), (16, Severity::Error),]
        );
    }

    #[test]
    fn ignores_hooks_in_plain_helpers_and_unconditional_calls() {
        let source = "import { useEffect, useState } from 'react';\nexport function useCounter() {\n  const [count] = useState(0);\n  useEffect(() => {}, [count]);\n  return [count];\n}\nexport function helperFactory() {\n  return useState(1);\n}\n";
        assert!(run("counter.tsx", source).is_empty());
    }

    #[test]
    fn ignores_non_react_qualified_hooks() {
        let source = "export function Panel({ store }: { store: Store }) {\n  return <div onClick={() => store.useState(1)} />;\n}\n";
        assert!(run("Panel.tsx", source).is_empty());
    }
}
