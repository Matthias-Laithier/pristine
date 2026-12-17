//! SAFE-20: banned `useEffect` and `useLayoutEffect`.

use rustc_hash::FxHashSet;
use tree_sitter::Node;

use super::common::{SCRIPT_LANGUAGES_SET, ScriptContext, callee_text, is_eligible, non_comment_children, text_of};
use crate::checks::definitions::{CheckLanguages, FileCheck};
use crate::clients::script_calls::{ScriptScopes, imported_names};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::parsing::subtree_nodes;
use crate::syntax::{ParsedFile, line_of};

const CHECK_ID: &str = "SAFE-20";
const REACT_MODULES: &[&str] = &["react", "preact/hooks", "preact/compat"];
const BANNED_EFFECTS: &[&str] = &["useEffect", "useLayoutEffect"];
const OTHER_IMPORT_TOKENS: &[&str] = &["useEffect", "useLayoutEffect", "React"];
const USE_EFFECT_FIX: &str = "derive state during render, run side effects in event handlers, or use query/external-store primitives (useSyncExternalStore, TanStack Query, router loaders) — do NOT move side effects into the render body";

fn use_effect_alias<'a>(parsed: &'a ParsedFile, node: Node<'_>) -> Option<&'a str> {
    let name = parsed.text_of(node.child_by_field_name("name"))?;
    if !BANNED_EFFECTS.contains(&name) {
        return None;
    }
    Some(text_of(
        parsed,
        node.child_by_field_name("alias")
            .or_else(|| node.child_by_field_name("name")),
    ))
}

fn collect_import_bindings<'a>(
    parsed: &'a ParsedFile,
    statement: Node<'a>,
    direct: &mut FxHashSet<&'a str>,
    namespaces: &mut FxHashSet<&'a str>,
) {
    for node in subtree_nodes(statement) {
        if node.kind() == "import_specifier" {
            if let Some(alias) = use_effect_alias(parsed, node) {
                direct.insert(alias);
            }
        } else if matches!(node.kind(), "import_clause" | "namespace_import") {
            for child in non_comment_children(node) {
                if child.kind() == "identifier" {
                    namespaces.insert(parsed.node_text(child));
                }
            }
        }
    }
}

struct EffectBindings<'a> {
    direct: FxHashSet<&'a str>,
    namespaces: FxHashSet<&'a str>,
    other_imports: FxHashSet<String>,
    has_react_import: bool,
}

fn react_effect_bindings<'a>(parsed: &'a ParsedFile) -> EffectBindings<'a> {
    let mut direct: FxHashSet<&'a str> = FxHashSet::default();
    let mut namespaces: FxHashSet<&'a str> = FxHashSet::default();
    let mut other_imports: FxHashSet<String> = FxHashSet::default();
    let mut has_react_import = false;
    for statement in parsed.nodes_of(&["import_statement"]) {
        let source = text_of(parsed, statement.child_by_field_name("source")).trim_matches(['"', '\'']);
        if REACT_MODULES.contains(&source) {
            has_react_import = true;
            collect_import_bindings(parsed, statement, &mut direct, &mut namespaces);
        } else {
            let statement_text = parsed.node_text(statement);
            if OTHER_IMPORT_TOKENS.iter().any(|token| statement_text.contains(token)) {
                other_imports.extend(imported_names(parsed, statement));
            }
        }
    }
    EffectBindings {
        direct,
        namespaces,
        other_imports,
        has_react_import,
    }
}

fn use_effect_calls(parsed: &ParsedFile, context: &ScriptContext<'_>) -> Vec<Finding> {
    let EffectBindings {
        mut direct,
        mut namespaces,
        other_imports,
        has_react_import,
    } = react_effect_bindings(parsed);
    let has_context = has_react_import || context.has_jsx();
    if has_context {
        for effect in BANNED_EFFECTS {
            if !other_imports.contains(*effect) {
                direct.insert(*effect);
            }
        }
    }
    if !other_imports.contains("React") {
        namespaces.insert("React");
    }
    let mut qualified: FxHashSet<String> = FxHashSet::default();
    for namespace in &namespaces {
        for effect in BANNED_EFFECTS {
            qualified.insert(format!("{namespace}.{effect}"));
        }
    }
    let mut scopes = ScriptScopes::new();
    let mut findings = Vec::new();
    for call in parsed.nodes_of(&["call_expression"]) {
        let callee = callee_text(parsed, call);
        if !(direct.contains(callee.as_ref()) || qualified.contains(callee.as_ref())) {
            continue;
        }
        let head = callee.split('.').next().unwrap_or("");
        if scopes.is_shadowed(parsed, call, head, false) {
            continue;
        }
        findings.push(Finding::code(
            parsed.path.clone(),
            line_of(call),
            CHECK_ID,
            Severity::Error,
            format!("do not use '{callee}'; {USE_EFFECT_FIX}"),
        ));
    }
    findings
}

pub fn check_banned_use_effect(parsed: &ParsedFile) -> Vec<Finding> {
    let text = &parsed.text;
    if !is_eligible(parsed, SCRIPT_LANGUAGES_SET, false)
        || !(text.contains("useEffect") || text.contains("useLayoutEffect"))
    {
        return Vec::new();
    }
    use_effect_calls(parsed, &ScriptContext::new(parsed))
}

pub const CHECK: FileCheck = FileCheck {
    check_id: CHECK_ID,
    title: "Banned useEffect and useLayoutEffect",
    summary: "Calls to React useEffect and useLayoutEffect (direct, aliased from react/preact, or via React.*) in JS/TS/JSX/TSX. Derive state during render, handle actions in event handlers, or use query/external-store primitives.",
    languages: CheckLanguages::ScriptOnly,
    run: check_banned_use_effect,
};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::checks::boundaries::frontend_a::common::tests::parse;
    use crate::syntax::Language;

    fn run(path: &str, source: &str, language: Language) -> Vec<Finding> {
        check_banned_use_effect(&parse(path, language, source))
    }

    fn lines(findings: &[Finding]) -> Vec<(usize, Severity)> {
        findings
            .iter()
            .map(|finding| (finding.line, finding.severity))
            .collect()
    }

    #[test]
    fn bans_use_effect_direct_aliased_and_namespace_calls() {
        let source = "import React, { useEffect, useEffect as runEffect } from \"react\";\nexport function Panel() {\n  useEffect(() => {}, []);\n  runEffect(() => {}, []);\n  React.useEffect(() => {}, []);\n  return <div />;\n}\n";
        assert_eq!(
            lines(&run("Panel.tsx", source, Language::Tsx)),
            [(3, Severity::Error), (4, Severity::Error), (5, Severity::Error),]
        );
    }

    #[test]
    fn bans_use_effect_and_use_layout_effect_in_typescript() {
        let source = "import * as ReactLib from \"react\";\nimport { useLayoutEffect } from \"react\";\nexport function useBadSync(fn: () => void): void {\n  ReactLib.useEffect(fn, [fn]);\n  useLayoutEffect(fn, [fn]);\n  ReactLib.useLayoutEffect(fn, [fn]);\n}\n";
        let findings = run("useBadSync.ts", source, Language::TypeScript);
        assert_eq!(
            lines(&findings),
            [(4, Severity::Error), (5, Severity::Error), (6, Severity::Error),]
        );
        assert!(findings[0].message.starts_with("do not use 'ReactLib.useEffect';"));
    }

    #[test]
    fn ignores_shadowed_and_non_react_unqualified_use_effect() {
        let plain = "export function run(useEffect: () => void) {\n  useEffect();\n}\ndeclare function useLayoutEffect(fn: () => void): void;\nexport function plain() { useLayoutEffect(() => {}); }\n";
        assert!(run("plain.ts", plain, Language::TypeScript).is_empty());
        let shadowed = "import { useEffect } from \"react\";\nexport function helper(useEffect: () => void) {\n  useEffect();\n}\nexport function Box() {\n  return <div />;\n}\n";
        assert!(run("Box.tsx", shadowed, Language::Tsx).is_empty());
    }
}
