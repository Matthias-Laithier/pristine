use super::*;
use crate::checks::boundaries::frontend_a::common::tests::{lines, parse};
use crate::reports::findings::Severity;
use crate::syntax::Language;

fn run(path: &str, language: Language, source: &str) -> Vec<Finding> {
    check_banned_use_effect(&parse(path, language, source))
}

#[test]
fn bans_use_effect_direct_aliased_and_namespace_calls() {
    let source = "import React, { useEffect, useEffect as runEffect } from \"react\";\nexport function Panel() {\n  useEffect(() => {}, []);\n  runEffect(() => {}, []);\n  React.useEffect(() => {}, []);\n  return <div />;\n}\n";
    let found = lines(&run("Panel.tsx", Language::Tsx, source));
    assert_eq!(
        found,
        [(3, Severity::Error), (4, Severity::Error), (5, Severity::Error)]
    );
}

#[test]
fn bans_use_effect_and_use_layout_effect_in_typescript() {
    let source = "import * as ReactLib from \"react\";\nimport { useLayoutEffect } from \"react\";\nexport function useBadSync(fn: () => void): void {\n  ReactLib.useEffect(fn, [fn]);\n  useLayoutEffect(fn, [fn]);\n  ReactLib.useLayoutEffect(fn, [fn]);\n}\n";
    let findings = run("useBadSync.ts", Language::TypeScript, source);
    assert_eq!(
        lines(&findings),
        [(4, Severity::Error), (5, Severity::Error), (6, Severity::Error)]
    );
    assert!(findings[0].message.starts_with("do not use 'ReactLib.useEffect';"));
}

#[test]
fn ignores_shadowed_and_non_react_unqualified_use_effect() {
    let plain = "export function run(useEffect: () => void) {\n  useEffect();\n}\ndeclare function useLayoutEffect(fn: () => void): void;\nexport function plain() { useLayoutEffect(() => {}); }\n";
    assert!(run("plain.ts", Language::TypeScript, plain).is_empty());
    let shadowed = "import { useEffect } from \"react\";\nexport function helper(useEffect: () => void) {\n  useEffect();\n}\nexport function Box() {\n  return <div />;\n}\n";
    assert!(run("Box.tsx", Language::Tsx, shadowed).is_empty());
}

#[test]
fn handles_comment_before_dot_in_namespace_call() {
    let shadowed = "export function run(React: { useEffect: () => void }) {\n  React /* c */ .useEffect();\n}\n";
    assert!(run("shadowed.ts", Language::TypeScript, shadowed).is_empty());
    let banned = "import React from \"react\";\nexport function Box() {\n  React /* c */ .useEffect(() => {}, []);\n  return <div />;\n}\n";
    assert_eq!(lines(&run("Box.tsx", Language::Tsx, banned)), [(3, Severity::Error)]);
}

#[test]
fn preserves_optional_chaining_with_comment() {
    let commented = "import React from \"react\";\nexport function Box() {\n  React?. /* c */ useEffect(() => {}, []);\n  return <div />;\n}\n";
    assert!(run("Box.tsx", Language::Tsx, commented).is_empty());
    let plain = "import React from \"react\";\nexport function Box() {\n  React?.useEffect(() => {}, []);\n  return <div />;\n}\n";
    assert!(run("Box.tsx", Language::Tsx, plain).is_empty());
}
