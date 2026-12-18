use super::{in_test_context, timers};
use crate::checks::definitions::{CheckLanguages, FileCheck};
use crate::clients::syntax::qualified_callee;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::calls::callee_of;
use crate::syntax::python_tests::is_python_test_module;
use crate::syntax::{Language, ParsedFile, line_of};
use regex::Regex;
use rustc_hash::{FxHashMap, FxHashSet};
use std::sync::LazyLock;
use tree_sitter::Node;
mod python;
#[cfg(test)]
mod tests;
use python::python_findings;
const CHECK_ID: &str = "TEST-3";
const OUTSIDE_WORLD: &str = "test reads the outside world through";
const SEED_FIX: &str = "seed it with random.seed or random.Random(seed), or inject fixed values";
const SLEEP_FIX: &str =
    "wait on an explicit signal from a fake, or poll for the condition with a deadline, instead of guessing a delay";
const CLOCK_FIX: &str =
    "freeze the clock with freezegun or time_machine, or inject a fixed timestamp instead of reading wall-clock time";
const SCRIPT_CLOCK_FIX: &str =
    "use fake timers, setSystemTime, or an explicit fixed Date instead of reading wall-clock time";
const SCRIPT_SEED_FIX: &str = "inject fixed values or a seeded random generator";
const IMPLICIT_MODULES: &[&str] = &["time", "random", "asyncio"];
const FIXES: &[(&str, &str)] = &[("sleep", SLEEP_FIX), ("random", SEED_FIX), ("clock", CLOCK_FIX)];
const SCRIPT_FIXES: &[(&str, &str)] = &[("random", SCRIPT_SEED_FIX), ("clock", SCRIPT_CLOCK_FIX)];
const PYTHON_MENTIONS: &[&str] = &["sleep", "random", "now", "today"];
const SCRIPT_MENTIONS: &[&str] = &["random", "setTimeout", "Date"];
const RUST_SLEEP_CALLS: &[&str] = &[
    "std::thread::sleep",
    "thread::sleep",
    "tokio::time::sleep",
    "async_std::task::sleep",
];
static CLOCK_TARGET: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\b(?:datetime|date|time)\b").ok());
pub const CHECK: FileCheck = FileCheck {
    check_id: CHECK_ID,
    title: "Nondeterministic Test Patterns",
    summary: "Python test modules (test paths that define test functions or classes, and conftest.py) that sleep directly in a test function outside loops, call module-level random functions without a seed, or read wall-clock time via datetime.now/datetime.today/date.today without clock freezing or patching. Files that patch sleep exempt sleeps, a zero sleep is \
a yield, and a seeded file exempts randomness. JS/TS/JSX/TSX .test/.spec callbacks check global Math.random, setTimeout, Date.now(), and zero-arg new Date(); proven Jest/Vitest fake timers in the same callback or enclosing beforeEach/beforeAll hook exempt timers and wall-clock time, while setSystemTime and spyOn(Date, ...) exempt wall-clock time.",
    languages: CheckLanguages::All,
    run: check_nondeterministic_tests,
};
fn lookup(fixes: &[(&'static str, &'static str)], kind: &str) -> Option<&'static str> {
    fixes.iter().find(|(name, _)| *name == kind).map(|(_, fix)| *fix)
}
fn finding(parsed: &ParsedFile, node: Node<'_>, callee: &str, kind: &str, script: bool) -> Finding {
    let fix = if script && let Some(fix) = lookup(SCRIPT_FIXES, kind) {
        fix
    } else {
        lookup(FIXES, kind).unwrap_or("")
    };
    Finding::code(
        parsed.path.clone(),
        line_of(node),
        CHECK_ID,
        Severity::Warning,
        format!("{OUTSIDE_WORLD} '{callee}()'; {fix}"),
    )
}
pub fn check_nondeterministic_tests(parsed: &ParsedFile) -> Vec<Finding> {
    if parsed.language == Language::Rust {
        return rust_findings(parsed);
    }
    if !parsed.is_test {
        return Vec::new();
    }
    let tokens: &[&str] = if parsed.language == Language::Python {
        PYTHON_MENTIONS
    } else {
        SCRIPT_MENTIONS
    };
    if !tokens.iter().any(|token| parsed.text.contains(token)) {
        return Vec::new();
    }
    match parsed.language {
        Language::Python if is_python_test_module(parsed) => python_findings(parsed),
        language if language.is_script() => {
            let candidates = timers::candidate_calls(parsed);
            if candidates.is_empty() {
                return Vec::new();
            }
            timers::nondeterministic_calls(parsed, &candidates)
                .into_iter()
                .map(|(node, callee, kind)| finding(parsed, node, callee, kind, true))
                .collect()
        }
        _ => Vec::new(),
    }
}
fn raw_calls(parsed: &ParsedFile) -> Vec<(Node<'_>, String)> {
    parsed
        .nodes_of(&["call"])
        .into_iter()
        .map(|node| (node, callee_of(&parsed.text, node).into_owned()))
        .collect()
}
fn implicit_module_names(parsed: &ParsedFile, heads: &FxHashSet<String>) -> FxHashSet<String> {
    if heads.is_empty() {
        return FxHashSet::default();
    }
    let mut uses: FxHashMap<&str, bool> = heads.iter().map(|head| (head.as_str(), true)).collect();
    for node in parsed.nodes_of(&["identifier"]) {
        let Some(is_module) = uses.get_mut(parsed.node_text(node)) else {
            continue;
        };
        let object = node.parent().and_then(|parent| parent.child_by_field_name("object"));
        *is_module &= object.is_some_and(|object| object.id() == node.id());
    }
    uses.into_iter()
        .filter(|(_, is_module)| *is_module)
        .map(|(head, _)| head.to_string())
        .collect()
}
fn implicit_heads(bindings: &FxHashMap<String, String>, raw: &[(Node<'_>, String)]) -> FxHashSet<String> {
    raw.iter()
        .filter_map(|(_, callee)| {
            let head = callee.split('.').next().unwrap_or("");
            (IMPLICIT_MODULES.contains(&head) && !bindings.contains_key(head)).then(|| head.to_string())
        })
        .collect()
}
fn qualified_calls<'a>(
    parsed: &ParsedFile,
    bindings: &FxHashMap<String, String>,
    raw: &[(Node<'a>, String)],
) -> Vec<(Node<'a>, String, String)> {
    let implicit = implicit_module_names(parsed, &implicit_heads(bindings, raw));
    raw.iter()
        .map(|(node, callee)| {
            let head = callee.split('.').next().unwrap_or("");
            let qualified = if implicit.contains(head) {
                callee.clone()
            } else {
                qualified_callee(callee, bindings).unwrap_or_default()
            };
            (*node, callee.clone(), qualified)
        })
        .collect()
}
fn rust_findings(parsed: &ParsedFile) -> Vec<Finding> {
    if (!parsed.is_test && !parsed.text.contains("test")) || !parsed.text.contains("sleep") {
        return Vec::new();
    }
    parsed
        .nodes_of(&["call_expression"])
        .into_iter()
        .filter(|call| in_test_context(parsed, *call))
        .filter_map(|call| {
            let callee = callee_of(&parsed.text, call);
            RUST_SLEEP_CALLS
                .contains(&callee.as_ref())
                .then(|| finding(parsed, call, &callee, "sleep", false))
        })
        .collect()
}
