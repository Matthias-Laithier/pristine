use super::check_script_pitfalls;
use crate::checks::boundaries::execution_b::test_support::{
    E, Python, Tsx, TypeScript, W, assert_messages, case, line_severity, parse, run,
};

const ASYNC_CALLBACKS: &str = include_str!("fixtures/async_callbacks.ts.txt");
const STATEFUL_REGEX: &str = include_str!("fixtures/stateful_regex.ts.txt");
const REACT_MUTATION: &str = include_str!("fixtures/react_mutation.tsx.txt");
const REDUCE_SPREAD: &str = include_str!("fixtures/reduce_spread.ts.txt");
const RUNTIME_TS: &str = include_str!("fixtures/runtime_ts.ts.txt");
const CATCHES: &str = include_str!("fixtures/catches.ts.txt");

#[test]
fn flags_async_foreach_callback() {
    let parsed = parse(
        "src/app.ts",
        TypeScript,
        "items.forEach(async (item) => { await work(item); });\n",
    );
    assert_eq!(check_script_pitfalls(&parsed).len(), 1);
}

#[test]
fn safe39_async_callback_and_regex_cases() {
    case! { check_script_pitfalls, "src/UserList.tsx", Tsx, REACT_MUTATION, [(2, E), (3, W), (4, W), (12, W)], [(0, "pass a comparator"), (1, "React component/hook 'UserList'"), (3, "React component/hook 'useSorted'")] };
    case! { check_script_pitfalls, "src/app.ts", TypeScript, REDUCE_SPREAD, [(1, E), (2, E), (3, E)], [] };
    case! { check_script_pitfalls, "src/app.ts", TypeScript, RUNTIME_TS, [(1, W), (3, W), (6, W), (12, W), (14, E), (15, E)], [(0, "erasableSyntaxOnly"), (2, "object literal")] };
    case! { check_script_pitfalls, "src/app.ts", TypeScript, CATCHES, [(1, W), (2, W), (3, W)], [(0, "redundant catch clause")] };
    let findings = run(check_script_pitfalls, "src/app.ts", ASYNC_CALLBACKS, TypeScript);
    let expected = [(1, E), (2, E), (4, E), (5, E), (7, W), (8, W)];
    assert_eq!(line_severity(&findings), expected);
    assert_eq!(
        findings[0].message,
        "forEach ignores returned promises; use for..of or bounded concurrency"
    );
    assert_eq!(
        findings[2].message,
        "async Promise executor swallows rejections; use an async function directly"
    );
    assert_messages(&findings, &[(4, "silent .catch()")]);
    case! { check_script_pitfalls, "src/app.ts", TypeScript, STATEFUL_REGEX, [(7, E), (8, E), (8, E)], [(1, "'GLOBAL_RE'"), (2, "'STICKY_RE'")] };
}

#[test]
fn safe39_keeps_assertion_messages_and_regex_guidance() {
    let findings = run(check_script_pitfalls, "src/app.ts", RUNTIME_TS, TypeScript);
    assert_eq!(
        findings[4].message,
        "chained type assertion bypasses type checking; validate or map explicitly"
    );
    let catches = run(check_script_pitfalls, "src/app.ts", CATCHES, TypeScript);
    assert_eq!(
        catches[1].message,
        "preserve the original error with '{ cause: err }' when wrapping exceptions"
    );
    let regex = run(check_script_pitfalls, "src/app.ts", STATEFUL_REGEX, TypeScript);
    assert!(regex.iter().all(|finding| finding.message.contains("matchAll()")));
}

#[test]
fn safe39_skips_tests_declarations_and_non_script_languages() {
    let bad = "enum E { A }\nitems.forEach(async (x) => { await work(x); });\n";
    assert!(run(check_script_pitfalls, "src/types.d.ts", bad, TypeScript).is_empty());
    assert!(run(check_script_pitfalls, "src/app.test.ts", bad, TypeScript).is_empty());
    assert!(run(check_script_pitfalls, "app/service.py", bad, Python).is_empty());
}
