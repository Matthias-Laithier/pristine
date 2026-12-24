use std::borrow::Cow;

use rustc_hash::{FxHashMap, FxHashSet};
use tree_sitter::Node;

use crate::checks::boundaries::frontend_a::common::{
    SCRIPT_LANGUAGES_SET, ScriptContext, callee_text, check_finding, is_eligible, non_comment_children, text_of,
};
use crate::checks::definitions::{CheckLanguages, FileCheck, FindingScope};
#[cfg(test)]
use crate::checks::rules::RustCoverage;
use crate::clients::script_calls::{ScriptScopes, imported_names};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::ParsedFile;
use crate::syntax::parsing::subtree_nodes;

#[cfg(test)]
mod tests;

const CHECK_ID: &str = "SAFE-20";
const REACT_MODULES: &[&str] = &["react", "preact/hooks", "preact/compat"];
const BANNED_EFFECTS: &[&str] = &["useEffect", "useLayoutEffect"];
const OTHER_IMPORT_TOKENS: &[&str] = &["useEffect", "useLayoutEffect", "React"];
const USE_EFFECT_FIX: &str = "derive state during render, run side effects in event handlers, or use query/external-store primitives (useSyncExternalStore, TanStack Query, router loaders) — do NOT move side effects into the render body";

pub const CHECK: FileCheck = FileCheck {
    check_id: CHECK_ID,
    anchor: FindingScope::Line,
    title: "Banned useEffect and useLayoutEffect",
    summary: "Calls to React useEffect and useLayoutEffect (direct, aliased from react/preact, or via React.*) in JS/TS/JSX/TSX. Derive state during render, handle actions in event handlers, or use query/external-store primitives.",
    languages: CheckLanguages::ScriptOnly,
    run: check_banned_use_effect,
};

#[cfg(test)]
pub const RUST_COVERAGE: Option<RustCoverage> = None;

#[derive(Default)]
struct EffectBindings<'a> {
    direct: FxHashSet<&'a str>,
    namespaces: FxHashSet<&'a str>,
    other_imports: FxHashSet<String>,
    has_react_import: bool,
}

impl<'a> EffectBindings<'a> {
    fn absorb(&mut self, parsed: &'a ParsedFile, statement: Node<'a>) {
        for node in subtree_nodes(statement) {
            self.absorb_node(parsed, node);
        }
    }

    fn absorb_node(&mut self, parsed: &'a ParsedFile, node: Node<'a>) {
        if node.kind() == "import_specifier" {
            let name = node.child_by_field_name("name");
            let alias = node.child_by_field_name("alias").or(name);
            if let Some(name) = parsed.text_of(name)
                && BANNED_EFFECTS.contains(&name)
            {
                self.direct.insert(text_of(parsed, alias));
            }
        }
        if matches!(node.kind(), "import_clause" | "namespace_import") {
            self.namespaces.extend(
                non_comment_children(node)
                    .into_iter()
                    .filter(|child| child.kind() == "identifier")
                    .map(|child| parsed.node_text(child)),
            );
        }
    }

    fn of(parsed: &'a ParsedFile) -> Self {
        let mut bindings = Self::default();
        if !parsed.text.contains("import") {
            return bindings;
        }
        for statement in parsed.nodes_of(&["import_statement"]) {
            let source = text_of(parsed, statement.child_by_field_name("source")).trim_matches(['"', '\'']);
            let raw = parsed.node_text(statement);
            let mentioned = OTHER_IMPORT_TOKENS.iter().any(|token| raw.contains(token));
            if REACT_MODULES.contains(&source) {
                bindings.has_react_import = true;
                bindings.absorb(parsed, statement);
            } else if mentioned {
                bindings.other_imports.extend(imported_names(parsed, statement));
            }
        }
        bindings
    }

    fn assume_react(&mut self, has_jsx: bool) {
        if self.has_react_import || has_jsx {
            let missing = BANNED_EFFECTS
                .iter()
                .filter(|effect| !self.other_imports.contains(**effect));
            self.direct.extend(missing.copied());
        }
        if !self.other_imports.contains("React") {
            self.namespaces.insert("React");
        }
    }
}

fn report_calls(
    parsed: &ParsedFile,
    candidates: Vec<(Node<'_>, Cow<'_, str>)>,
    counts: &FxHashMap<String, usize>,
    imported: &FxHashSet<&str>,
) -> Vec<Finding> {
    let mut scopes = ScriptScopes::new();
    let mut found = Vec::new();
    for (call, callee) in candidates {
        let head = call_head(callee.as_ref());
        let accounted = counts[head] + usize::from(imported.contains(head));
        if parsed.text.matches(head).take(accounted + 1).count() > accounted
            && scopes.is_shadowed(parsed, call, head, false)
        {
            continue;
        }
        let message = format!("do not use '{callee}'; {USE_EFFECT_FIX}");
        found.push(check_finding!(parsed, call, Severity::Error, message));
    }
    found
}

fn callee_name<'a>(parsed: &'a ParsedFile, call: Node<'_>) -> Cow<'a, str> {
    let callee = callee_text(parsed, call);
    if !callee.contains('/') || callee.contains("?.") {
        return callee;
    }
    let Some(member) = call
        .child_by_field_name("function")
        .filter(|n| n.kind() == "member_expression")
    else {
        return callee;
    };
    let (Some(obj), Some(prop)) = (
        parsed.text_of(member.child_by_field_name("object")),
        parsed.text_of(member.child_by_field_name("property")),
    ) else {
        return callee;
    };
    Cow::Owned(format!("{obj}.{prop}"))
}

fn call_head(callee: &str) -> &str {
    callee.split('.').next().unwrap_or("")
}

fn use_effect_calls<'a>(parsed: &'a ParsedFile, context: &ScriptContext<'a>) -> Vec<Finding> {
    let mut bindings = EffectBindings::of(parsed);
    let imported: FxHashSet<&str> = bindings.direct.iter().chain(&bindings.namespaces).copied().collect();
    bindings.assume_react(!bindings.has_react_import && context.has_jsx());
    let (mut counts, mut candidates) = (FxHashMap::<String, usize>::default(), Vec::new());
    for call in parsed.nodes_of(&["call_expression"]) {
        let callee = callee_name(parsed, call);
        let qualified = callee
            .split_once('.')
            .is_some_and(|(space, effect)| bindings.namespaces.contains(space) && BANNED_EFFECTS.contains(&effect));
        if !bindings.direct.contains(callee.as_ref()) && !qualified {
            continue;
        }
        let head = call_head(callee.as_ref());
        match counts.get_mut(head) {
            Some(count) => *count += 1,
            None => {
                counts.insert(head.to_string(), 1);
            }
        }
        candidates.push((call, callee));
    }
    report_calls(parsed, candidates, &counts, &imported)
}

pub fn check_banned_use_effect(parsed: &ParsedFile) -> Vec<Finding> {
    let mentions = parsed.text.contains("useEffect") || parsed.text.contains("useLayoutEffect");
    if !mentions || !is_eligible(parsed, SCRIPT_LANGUAGES_SET, false) {
        return Vec::new();
    }
    use_effect_calls(parsed, &ScriptContext::new(parsed))
}
