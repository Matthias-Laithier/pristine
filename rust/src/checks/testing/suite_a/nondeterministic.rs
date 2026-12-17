//! TEST-3: nondeterministic test patterns.
//!
//! Port of `pristine/checks/testing/nondeterministic_tests/check.py`; the
//! JS/TS timer analysis lives in [`super::timers`].

use std::sync::LazyLock;

use regex::Regex;
use rustc_hash::{FxHashMap, FxHashSet};
use tree_sitter::Node;

use super::timers;
use crate::checks::definitions::{CheckLanguages, FileCheck};
use crate::clients::syntax::{import_bindings, qualified_callee};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::calls::callee_of;
use crate::syntax::python_scopes::{ancestors, enclosing_functions};
use crate::syntax::python_tests::is_python_test_module;
use crate::syntax::{Language, ParsedFile, line_of};

const CHECK_ID: &str = "TEST-3";
const UNSEEDED_EXEMPT: &[&str] = &[
    "random.seed",
    "random.Random",
    "random.SystemRandom",
    "random.getstate",
    "random.setstate",
];
const SEEDING_CALLS: &[&str] = &["random.seed", "random.Random"];
const WALL_CLOCK_CALLS: &[&str] = &[
    "datetime.datetime.now",
    "datetime.datetime.today",
    "datetime.date.today",
];
const PATCH_CALLEES: &[&str] = &["patch", "patch.object", "monkeypatch.setattr"];
const IMPLICIT_MODULES: &[&str] = &["time", "random", "asyncio"];
const SLEEP_CALLS: &[&str] = &["time.sleep", "asyncio.sleep"];
const CLOCK_FREEZE_NAMES: &[&str] = &["freezegun", "freeze_time", "time_machine"];
const LOOP_KINDS: &[&str] = &["while_statement", "for_statement"];
const FIXES: &[(&str, &str)] = &[
    (
        "sleep",
        "wait on an explicit signal from a fake, or poll for the condition with a deadline, instead of guessing a delay",
    ),
    (
        "random",
        "seed it with random.seed or random.Random(seed), or inject fixed values",
    ),
    (
        "clock",
        "freeze the clock with freezegun or time_machine, or inject a fixed timestamp instead of reading wall-clock time",
    ),
];
const SCRIPT_FIXES: &[(&str, &str)] = &[
    ("random", "inject fixed values or a seeded random generator"),
    (
        "clock",
        "use fake timers, setSystemTime, or an explicit fixed Date instead of reading wall-clock time",
    ),
];

static CLOCK_TARGET: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\b(?:datetime|date|time)\b").expect("valid clock target regex"));

fn fix_for(kind: &str, script: bool) -> &'static str {
    if script {
        SCRIPT_FIXES
            .iter()
            .find(|(name, _)| *name == kind)
            .map(|(_, fix)| *fix)
            .unwrap_or_else(|| {
                FIXES
                    .iter()
                    .find(|(name, _)| *name == kind)
                    .map(|(_, fix)| *fix)
                    .unwrap_or("")
            })
    } else {
        FIXES
            .iter()
            .find(|(name, _)| *name == kind)
            .map(|(_, fix)| *fix)
            .unwrap_or("")
    }
}

fn implicit_module_names(parsed: &ParsedFile, heads: &FxHashSet<String>) -> FxHashSet<String> {
    if heads.is_empty() {
        return FxHashSet::default();
    }
    let mut uses: FxHashMap<&str, bool> = heads.iter().map(|head| (head.as_str(), true)).collect();
    for node in parsed.nodes_of(&["identifier"]) {
        let name = parsed.node_text(node);
        if let Some(is_module) = uses.get_mut(name) {
            *is_module &= node
                .parent()
                .and_then(|parent| parent.child_by_field_name("object"))
                .is_some_and(|object| object.id() == node.id());
        }
    }
    uses.into_iter()
        .filter(|(_, is_module)| *is_module)
        .map(|(head, _)| head.to_string())
        .collect()
}

fn is_patch_call(callee: &str) -> bool {
    PATCH_CALLEES.contains(&callee) || callee.ends_with(".patch") || callee.ends_with(".patch.object")
}

fn is_sleep_patched(parsed: &ParsedFile, raw_calls: &[(Node<'_>, String)]) -> bool {
    raw_calls.iter().any(|(node, callee)| {
        is_patch_call(callee)
            && node
                .child_by_field_name("arguments")
                .is_some_and(|arguments| parsed.node_text(arguments).contains("sleep"))
    })
}

fn is_clock_frozen(
    parsed: &ParsedFile,
    bindings: &FxHashMap<String, String>,
    raw_calls: &[(Node<'_>, String)],
) -> bool {
    if bindings.values().any(|target| {
        let head = target.split('.').next().unwrap_or("");
        let tail = target.rsplit('.').next().unwrap_or("");
        CLOCK_FREEZE_NAMES.contains(&head) || CLOCK_FREEZE_NAMES.contains(&tail)
    }) {
        return true;
    }
    if raw_calls
        .iter()
        .any(|(_, callee)| CLOCK_FREEZE_NAMES.contains(&callee.rsplit('.').next().unwrap_or("")))
    {
        return true;
    }
    raw_calls.iter().any(|(node, callee)| {
        is_patch_call(callee)
            && node
                .child_by_field_name("arguments")
                .is_some_and(|arguments| CLOCK_TARGET.is_match(parsed.node_text(arguments)))
    })
}

fn kind_of(qualified: &str, seeded: bool, clock_frozen: bool) -> Option<&'static str> {
    if SLEEP_CALLS.contains(&qualified) {
        return Some("sleep");
    }
    if WALL_CLOCK_CALLS.contains(&qualified) && !clock_frozen {
        return Some("clock");
    }
    if qualified.split('.').next().unwrap_or("") == "random"
        && !qualified.contains('(')
        && !seeded
        && !UNSEEDED_EXEMPT.contains(&qualified)
    {
        return Some("random");
    }
    None
}

fn is_tolerated_sleep(parsed: &ParsedFile, call: Node<'_>) -> bool {
    let Some(function) = enclosing_functions(call).into_iter().next() else {
        return true;
    };
    let name = function
        .child_by_field_name("name")
        .map(|name| parsed.node_text(name))
        .unwrap_or("");
    if !name.starts_with("test") {
        return true;
    }
    if parsed.text_of(call.child_by_field_name("arguments")) == Some("(0)") {
        return true;
    }
    for holder in ancestors(call) {
        if holder.id() == function.id() {
            return false;
        }
        if LOOP_KINDS.contains(&holder.kind()) {
            return true;
        }
    }
    false
}

fn in_test_function(parsed: &ParsedFile, call: Node<'_>) -> bool {
    enclosing_functions(call)
        .into_iter()
        .next()
        .and_then(|function| function.child_by_field_name("name"))
        .is_some_and(|name| parsed.node_text(name).starts_with("test"))
}

fn python_findings(parsed: &ParsedFile) -> Vec<Finding> {
    let bindings = import_bindings(parsed);
    let raw_calls: Vec<(Node<'_>, String)> = parsed
        .nodes_of(&["call"])
        .into_iter()
        .map(|node| (node, callee_of(&parsed.text, node).into_owned()))
        .collect();
    let heads: FxHashSet<String> = raw_calls
        .iter()
        .filter_map(|(_, callee)| {
            let head = callee.split('.').next().unwrap_or("");
            (IMPLICIT_MODULES.contains(&head) && !bindings.contains_key(head)).then(|| head.to_string())
        })
        .collect();
    let implicit = implicit_module_names(parsed, &heads);
    let calls: Vec<(Node<'_>, String, String)> = raw_calls
        .iter()
        .map(|(node, callee)| {
            let qualified = if implicit.contains(callee.split('.').next().unwrap_or("")) {
                callee.clone()
            } else {
                qualified_callee(callee, &bindings).unwrap_or_default()
            };
            (*node, callee.clone(), qualified)
        })
        .collect();
    let seeded = calls.iter().any(|(node, _, qualified)| {
        SEEDING_CALLS.contains(&qualified.as_str())
            && node
                .child_by_field_name("arguments")
                .is_some_and(|arguments| arguments.named_child_count() > 0)
    });
    let sleep_patched = is_sleep_patched(parsed, &raw_calls);
    let clock_frozen = is_clock_frozen(parsed, &bindings, &raw_calls);
    let mut findings = Vec::new();
    for (node, callee, qualified) in &calls {
        let Some(kind) = kind_of(qualified, seeded, clock_frozen) else {
            continue;
        };
        if kind == "sleep" && (sleep_patched || is_tolerated_sleep(parsed, *node)) {
            continue;
        }
        if kind == "clock" && !in_test_function(parsed, *node) {
            continue;
        }
        findings.push(Finding::code(
            parsed.path.clone(),
            line_of(*node),
            CHECK_ID,
            Severity::Warning,
            format!(
                "test reads the outside world through '{callee}()'; {}",
                fix_for(kind, false)
            ),
        ));
    }
    findings
}

fn script_findings(parsed: &ParsedFile) -> Vec<Finding> {
    let candidates = timers::candidate_calls(parsed);
    if candidates.is_empty() {
        return Vec::new();
    }
    timers::nondeterministic_calls(parsed, &candidates)
        .into_iter()
        .map(|(node, callee, kind)| {
            Finding::code(
                parsed.path.clone(),
                line_of(node),
                CHECK_ID,
                Severity::Warning,
                format!(
                    "test reads the outside world through '{callee}()'; {}",
                    fix_for(kind, true)
                ),
            )
        })
        .collect()
}

fn mentions(parsed: &ParsedFile) -> bool {
    let tokens: &[&str] = if parsed.language == Language::Python {
        &["sleep", "random", "now", "today"]
    } else {
        &["random", "setTimeout", "Date"]
    };
    tokens.iter().any(|token| parsed.text.contains(token))
}

pub fn check_nondeterministic_tests(parsed: &ParsedFile) -> Vec<Finding> {
    if !parsed.is_test || !mentions(parsed) {
        return Vec::new();
    }
    match parsed.language {
        Language::Python if is_python_test_module(parsed) => python_findings(parsed),
        language if language.is_script() => script_findings(parsed),
        _ => Vec::new(),
    }
}

pub const CHECK: FileCheck = FileCheck {
    check_id: CHECK_ID,
    title: "Nondeterministic Test Patterns",
    summary: "Python test modules (test paths that define test functions or classes, and conftest.py) that sleep directly in a test function outside loops, call module-level random functions without a seed, or read wall-clock time via datetime.now/datetime.today/date.today without clock freezing or patching. Files that patch sleep exempt sleeps, a zero sleep is a yield, and a seeded file exempts randomness. JS/TS/JSX/TSX .test/.spec callbacks check global Math.random, setTimeout, Date.now(), and zero-arg new Date(); proven Jest/Vitest fake timers in the same callback or enclosing beforeEach/beforeAll hook exempt timers and wall-clock time, while setSystemTime and spyOn(Date, ...) exempt wall-clock time.",
    languages: CheckLanguages::All,
    run: check_nondeterministic_tests,
};

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    const SOURCE: &str = "import random\nimport time\n\n\ndef test_welcome_email_is_sent(smtp_server):\n    register_user(email=\"marc@example.com\")\n    time.sleep(2)\n    assert random.choice([\"marc\", \"lea\"]) in smtp_server.recipients\n    time.sleep(0)\n\n\ndef test_welcome_email_is_retried(smtp_server):\n    for _ in range(3):\n        time.sleep(0.1)\n\n\ndef wait_until_sent(smtp_server, timeout):\n    deadline = time.time() + timeout\n    while not smtp_server.sent and time.time() < deadline:\n        time.sleep(0.05)\n\n\ndef slow_send(message):\n    time.sleep(0.1)\n";

    fn parse(path: &str, language: Language, source: &str) -> ParsedFile {
        ParsedFile::parse(
            path.to_string(),
            language,
            source.to_string(),
            crate::files::path_roles::is_test_path(Path::new(path)),
        )
        .expect("parse fixture")
    }

    fn python(path: &str, source: &str) -> Vec<Finding> {
        check_nondeterministic_tests(&parse(path, Language::Python, source))
    }

    fn script(path: &str, source: &str) -> Vec<Finding> {
        check_nondeterministic_tests(&parse(path, Language::TypeScript, source))
    }

    fn lines(findings: &[Finding]) -> Vec<usize> {
        findings.iter().map(|finding| finding.line).collect()
    }

    #[test]
    fn reports_unbounded_sleeps_and_random_reads() {
        let found = python("tests/test_welcome.py", SOURCE);
        assert_eq!(lines(&found), [7, 8]);
        assert_eq!(
            found[0].message,
            "test reads the outside world through 'time.sleep()'; wait on an explicit signal from a fake, or poll for the condition with a deadline, instead of guessing a delay"
        );
    }

    #[test]
    fn files_without_tests_are_exempt_unless_they_are_conftest() {
        let load_script = "import random\n\n\ndef send_requests():\n    return random.random()\n";
        assert!(python("benchmark/load_test.py", load_script).is_empty());
        assert_eq!(lines(&python("tests/conftest.py", SOURCE)), [7, 8]);
    }

    #[test]
    fn implicit_modules_are_resolved_unless_shadowed() {
        let unimported = "def test_welcome_email_is_sent(smtp_server):\n    time.sleep(2)\n\n\ndef test_timer_is_a_parameter(time):\n    time.sleep(2)\n";
        assert!(python("tests/test_welcome.py", unimported).is_empty());
        let mixed = "def test_welcome_email_is_sent(time):\n    time.sleep(2)\n    assert random.choice([\"marc\", \"lea\"]) == \"marc\"\n\n\ndef test_shipping_method_is_random():\n    assert random.choice([\"standard\", \"express\"]) in {\"standard\", \"express\"}\n";
        assert_eq!(lines(&python("tests/test_mixed.py", mixed)), [3, 7]);
        let unshadowed = "def test_retry_backs_off():\n    time.sleep(2)\n";
        assert_eq!(lines(&python("tests/test_retry.py", unshadowed)), [2]);
    }

    #[test]
    fn seeds_and_patched_sleeps_are_exempt() {
        let seeded = "import random\n\nrandom.seed(7)\n\n\ndef test_shuffled_invoices_are_sorted():\n    assert sort_invoices(random.sample(INVOICES, 3)) == sorted(INVOICES)\n";
        let patched = "import time\n\n\ndef test_retry_backs_off(monkeypatch):\n    monkeypatch.setattr(time, \"sleep\", lambda seconds: None)\n    time.sleep(5)\n";
        assert!(python("tests/test_seeded.py", seeded).is_empty());
        assert!(python("tests/test_patched.py", patched).is_empty());
        assert!(python("app/welcome.py", SOURCE).is_empty());
    }

    #[test]
    fn wall_clock_reads_need_freezing_or_patching() {
        let unfrozen = "import datetime as dt\nimport time\nfrom datetime import date, datetime\ndef test_clock() -> None:\n    assert datetime.now() and datetime.today() and date.today() and dt.datetime.now()\n    assert time.monotonic() >= 0 and time.perf_counter() >= 0\n";
        let frozen = "from datetime import datetime\nfrom freezegun import freeze_time\n@freeze_time('2025-01-01')\ndef test_ok() -> None:\n    assert datetime.now().year == 2025\n";
        let patched = "from datetime import date\nfrom unittest.mock import patch\ndef test_ok() -> None:\n    with patch('app.date'):\n        assert date.today()\n";
        assert_eq!(lines(&python("tests/test_clk.py", unfrozen)), [5, 5, 5, 5]);
        assert!(python("tests/test_frz.py", frozen).is_empty());
        assert!(python("tests/test_pat.py", patched).is_empty());
    }

    #[test]
    fn reports_script_random_and_real_timer_calls() {
        let source = "import {it as check, vi as clock} from \"vitest\";\nfunction helper() { setTimeout(done, 10); }\ncheck(\"real\", async () => {\n  const value = Math.random();\n  await new Promise(resolve => setTimeout(resolve, 20));\n  clock.useFakeTimers();\n  setTimeout(done, 20);\n  Math.random();\n  clock.useRealTimers();\n  setTimeout(done, 20);\n});\ncheck(\"other\", () => setTimeout(done, 20));\n";
        for extension in ["test.ts", "spec.tsx"] {
            let found = script(&format!("tests/orders.{extension}"), source);
            assert_eq!(lines(&found), [4, 5, 8, 10, 12], "{extension}");
        }
    }

    #[test]
    fn script_timer_hooks_are_suite_scoped() {
        let source = "import {describe, test, beforeEach, vi} from \"vitest\";\ndescribe(\"fake\", () => {\n  beforeEach(() => vi.useFakeTimers());\n  test(\"fake\", () => setTimeout(done, 2));\n  test(\"restored\", () => { vi.useRealTimers(); setTimeout(done, 2); });\n});\ndescribe(\"real\", () => {\n  test(\"real\", () => setTimeout(done, 2));\n});\ntest(\"top\", () => setTimeout(done, 2));\n";
        assert_eq!(lines(&script("tests/orders.test.ts", source)), [5, 8, 10]);
    }

    #[test]
    fn script_shadowed_or_conditional_fakes_do_not_exempt() {
        let source = "import {test, vi} from \"vitest\";\ntest(\"shadow\", (vi) => { vi.useFakeTimers(); setTimeout(done, 2); });\ntest(\"conditional\", () => { if (ready) vi.useFakeTimers(); setTimeout(done, 2); });\ntest(\"nested\", () => { const helper = () => vi.useFakeTimers(); setTimeout(done, 2); });\ntest(\"globals\", (Math, setTimeout) => { Math.random(); setTimeout(done, 2); });\nfunction helper(test) { test(\"custom\", () => Math.random()); }\n";
        assert_eq!(lines(&script("tests/orders.test.ts", source)), [2, 3, 4]);
        assert!(script("orders.ts", "test(\"x\", () => Math.random());").is_empty());
    }

    #[test]
    fn script_catch_and_loop_shadowing_is_lexically_scoped() {
        let bodies = [
            "try { fail(); } catch (Math) { Math.random(); }",
            "try { fail(); } catch ({Math}) { Math.random(); }",
            "for (const setTimeout of fakes) { setTimeout(done, 5); }",
            "for (const Math in fakes) Math.random();",
            "for (let setTimeout = fake; ready; advance()) { setTimeout(done, 5); }",
            "try{fail()}catch(Math){Math.random()} for(const setTimeout of fakes){setTimeout(done,5)}",
        ];
        for body in bodies {
            let shadowed = format!("test(\"local\", () => {{\n  {body}\n}});");
            assert!(script("tests/lexical.test.ts", &shadowed).is_empty(), "{body}");
            let outer = format!("test(\"local\", () => {{\n  {body}\n  Math.random();\n  setTimeout(done, 5);\n}});");
            assert_eq!(lines(&script("tests/lexical.test.ts", &outer)), [3, 4], "{body}");
        }
    }

    #[test]
    fn script_resolution_preserves_scope_and_timer_semantics() {
        let cases = [
            (
                "test(\"é\", () => { { const Math = { random: () => 0 }; Math.random(); } Math.random(); });",
                1,
            ),
            (
                "test(\"é\", () => { { var Math = { random: () => 0 }; } Math.random(); });",
                0,
            ),
            (
                "test(\"é\", () => { function inner(Math: { random: () => number }) { Math.random(); } });",
                0,
            ),
            (
                "describe(\"outer\", () => { beforeEach(() => { vi.useFakeTimers(); }); describe(\"inner\", () => { test(\"é\", () => { setTimeout(() => {}, 1); Math.random(); }); }); });",
                1,
            ),
            (
                "beforeAll(() => { vi.useFakeTimers(); }); test(\"é\", () => { vi.useRealTimers(); setTimeout(() => {}, 1); });",
                1,
            ),
            (
                "beforeEach(() => { vi.useFakeTimers(); vi.useRealTimers(); }); test(\"é\", () => { setTimeout(() => {}, 1); });",
                1,
            ),
            (
                "test(\"é\", () => { const vi = { useFakeTimers: () => 0 }; vi.useFakeTimers(); setTimeout(() => {}, 1); });",
                1,
            ),
        ];
        for (source, expected) in cases {
            assert_eq!(script("tests/behavior.test.ts", source).len(), expected, "{source}");
        }
    }

    #[test]
    fn script_destructuring_defaults_are_reads_not_bindings() {
        let source =
            "test(\"random\", () => {\n    const {value = Math.random()} = options;\n    Math.random();\n});\n";
        for extension in ["ts", "tsx", "js"] {
            let language = match extension {
                "tsx" => Language::Tsx,
                "js" => Language::JavaScript,
                _ => Language::TypeScript,
            };
            let found =
                check_nondeterministic_tests(&parse(&format!("tests/random.test.{extension}"), language, source));
            assert_eq!(lines(&found), [2, 3], "{extension}");
        }
    }

    #[test]
    fn script_unproven_timer_setup_is_not_owned() {
        let source = "import {test, beforeEach, vi} from \"@jest/globals\";\nimport {jest as clock} from \"@jest/globals\";\nbeforeEach(() => { ready && clock.useFakeTimers(); });\ntest(\"logical\", () => setTimeout(done, 2));\ntest(\"deferred\", () => { helper(() => clock.useFakeTimers()); setTimeout(done, 2); });\ntest(\"late\", () => { setTimeout(done, 2); clock.useFakeTimers(); });\ntest(\"real\", () => { clock.useFakeTimers(); if (ready) clock.useRealTimers(); setTimeout(done, 2); });\ntest(\"replaced\", () => { clock = custom; clock.useFakeTimers(); setTimeout(done, 2); });\n";
        assert_eq!(lines(&script("tests/orders.test.ts", source)), [4, 5, 6, 7, 8]);
    }

    #[test]
    fn script_wall_clock_calls_need_faking_or_explicit_dates() {
        let source = "import {describe, test, beforeEach, vi} from 'vitest';\ntest('unfrozen', () => {\n  new Date();\n  Date.now();\n  new Date('2025-01-01');\n  new Date(1700000000000);\n});\ntest('set', () => { vi.setSystemTime(new Date('2025-01-01')); new Date(); Date.now(); });\ntest('spy', () => { vi.spyOn(Date, 'now').mockReturnValue(1); Date.now(); });\ndescribe('hook', () => {\n  beforeEach(() => vi.useFakeTimers());\n  test('ok', () => { new Date(); Date.now(); });\n});\n";
        let mut found = lines(&script("tests/clk.test.ts", source));
        found.sort_unstable();
        assert_eq!(found, [3, 4]);
    }
}
