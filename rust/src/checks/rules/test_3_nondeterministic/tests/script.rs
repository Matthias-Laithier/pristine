use super::*;
const SCOPED_CASES: &[(&str, usize)] = &[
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
];
const HOOK_CASES: &[(&str, usize)] = &[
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
#[test]
fn reports_script_random_and_real_timer_calls() {
    let source = "import {it as check, vi as clock} from \"vitest\";\nfunction helper() { setTimeout(done, 10); }\ncheck(\"real\", async () => {\n  const value = Math.random();\n  await new Promise(resolve => \
setTimeout(resolve, 20));\n  clock.useFakeTimers();\n  setTimeout(done, 20);\n  Math.random();\n  clock.useRealTimers();\n  setTimeout(done, 20);\n});\ncheck(\"other\", () => setTimeout(done, 20));\n";
    for extension in ["test.ts", "spec.tsx"] {
        let found = script(&format!("tests/orders.{extension}"), source);
        assert_eq!(lines(&found), [4, 5, 8, 10, 12], "{extension}");
    }
}
#[test]
fn script_timer_hooks_are_suite_scoped() {
    let source = "import {describe, test, beforeEach, vi} from \"vitest\";\ndescribe(\"fake\", () => {\n  beforeEach(() => vi.useFakeTimers());\n  test(\"fake\", () => setTimeout(done, 2));\n  test(\"restored\", \
() => { vi.useRealTimers(); setTimeout(done, 2); });\n});\ndescribe(\"real\", () => {\n  test(\"real\", () => setTimeout(done, 2));\n});\ntest(\"top\", () => setTimeout(done, 2));\n";
    assert_eq!(lines(&script("tests/orders.test.ts", source)), [5, 8, 10]);
}
#[test]
fn script_shadowed_or_conditional_fakes_do_not_exempt() {
    let source = "import {test, vi} from \"vitest\";\ntest(\"shadow\", (vi) => { vi.useFakeTimers(); setTimeout(done, 2); });\ntest(\"conditional\", () => { if (ready) vi.useFakeTimers(); setTimeout(done, 2); });\ntest(\"nested\", () => \
{ const helper = () => vi.useFakeTimers(); setTimeout(done, 2); });\ntest(\"globals\", (Math, setTimeout) => { Math.random(); setTimeout(done, 2); });\nfunction helper(test) { test(\"custom\", () => Math.random()); }\n";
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
fn assert_case_counts(cases: &[(&str, usize)]) {
    for (source, expected) in cases {
        assert_eq!(script("tests/behavior.test.ts", source).len(), *expected, "{source}");
    }
}
#[test]
fn script_resolution_preserves_lexical_scope() {
    assert_case_counts(SCOPED_CASES);
}
#[test]
fn script_resolution_preserves_timer_hook_semantics() {
    assert_case_counts(HOOK_CASES);
}
#[test]
fn script_destructuring_defaults_are_reads_not_bindings() {
    let source = "test(\"random\", () => {\n    const {value = Math.random()} = options;\n    Math.random();\n});\n";
    for extension in ["ts", "tsx", "js"] {
        let language = match extension {
            "tsx" => Language::Tsx,
            "js" => Language::JavaScript,
            _ => Language::TypeScript,
        };
        let found = check_nondeterministic_tests(&parse(&format!("tests/random.test.{extension}"), language, source));
        assert_eq!(lines(&found), [2, 3], "{extension}");
    }
}
#[test]
fn script_unproven_timer_setup_is_not_owned() {
    let source = "import {test, beforeEach, vi} from \"@jest/globals\";\nimport {jest as clock} from \"@jest/globals\";\nbeforeEach(() => { ready && clock.useFakeTimers(); });\ntest(\"logical\", () => setTimeout(done, 2));\ntest(\"deferred\", () => { helper(() => clock.useFakeTimers()); setTimeout(done, \
2); });\ntest(\"late\", () => { setTimeout(done, 2); clock.useFakeTimers(); });\ntest(\"real\", () => { clock.useFakeTimers(); if (ready) clock.useRealTimers(); setTimeout(done, 2); });\ntest(\"replaced\", () => { clock = custom; clock.useFakeTimers(); setTimeout(done, 2); });\n";
    assert_eq!(lines(&script("tests/orders.test.ts", source)), [4, 5, 6, 7, 8]);
}
#[test]
fn script_wall_clock_calls_need_faking_or_explicit_dates() {
    let source = "import {describe, test, beforeEach, vi} from 'vitest';\ntest('unfrozen', () => {\n  new Date();\n  Date.now();\n  new Date('2025-01-01');\n  new Date(1700000000000);\n});\ntest('set', () => { vi.setSystemTime(new Date('2025-01-01')); \
new Date(); Date.now(); });\ntest('spy', () => { vi.spyOn(Date, 'now').mockReturnValue(1); Date.now(); });\ndescribe('hook', () => {\n  beforeEach(() => vi.useFakeTimers());\n  test('ok', () => { new Date(); Date.now(); });\n});\n";
    let mut found = lines(&script("tests/clk.test.ts", source));
    found.sort_unstable();
    assert_eq!(found, [3, 4]);
}
