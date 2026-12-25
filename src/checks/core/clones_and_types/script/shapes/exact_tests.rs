use crate::syntax::{Language, parse_tree};

use super::super::super::patterns::qualifies_script_complexity;
use super::super::{long_script_functions_in_tree, table_for};
use super::serialize_body_key_with_complexity;

const CASES: &[(Language, &str, bool)] = &[
    (
        Language::TypeScript,
        "function flatShort() { const a = 1; const b = 2; const c = 3; const d = 4; const e = 5; return a + b + c + d + e; }",
        false,
    ),
    (
        Language::TypeScript,
        "function flatLong() { const a = 1; const b = 2; const c = 3; const d = 4; const e = 5; const f = 6; const g = 7; const h = 8; const i = 9; return a + b + c + d + e + f + g + h + i; }",
        true,
    ),
    (
        Language::TypeScript,
        "function branched(x: number) { // comment\n if (x > 0) { const a = 1; const b = 2; const c = 3; return a + b + c; } return 0; }",
        true,
    ),
    (
        Language::TypeScript,
        "function withNested(x: number) { const a = 1; const b = 2; const c = 3; const d = 4; const inner = () => { if (x > 0) { return 1; } return 2; }; return a + b + c + d + inner(); }",
        false,
    ),
    (
        Language::TypeScript,
        "function withClass() { const a = 1; const b = 2; const c = 3; const d = 4; const e = 5; class Inner { run(x: number) { if (x > 0) { return 1; } return 0; } } return a + b + c + d + e + new Inner().run(1); }",
        false,
    ),
    (
        Language::Tsx,
        "function view(flag: boolean) { const a = 1; const b = 2; const c = 3; const d = 4; const el = flag ? <div><span>ok</span></div> : <span />; return a + b + c + d + (el ? 1 : 0); }",
        true,
    ),
];

fn check_case(language: Language, source: &str, expected: bool) {
    let tree = parse_tree(language, source.as_bytes()).expect("parse");
    let table = table_for(language);
    let longs = long_script_functions_in_tree(tree.root_node(), table);
    assert!(!longs.is_empty(), "expected at least one long function in: {source}");
    for (_, body) in longs {
        let direct = qualifies_script_complexity(body, table);
        let (_, fused) = serialize_body_key_with_complexity(body, source.as_bytes(), table);
        assert_eq!(fused, direct, "fused mismatch for: {source}");
        assert_eq!(fused, expected, "unexpected qualification for: {source}");
    }
}

#[test]
fn fused_complexity_matches_direct_walk() {
    for &(language, source, expected) in CASES {
        check_case(language, source, expected);
    }
}
