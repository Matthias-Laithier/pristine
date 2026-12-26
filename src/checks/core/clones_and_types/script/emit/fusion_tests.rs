use rustc_hash::FxHashMap;
use tree_sitter::Node;

use crate::syntax::{Language, parse_tree};

use super::super::patterns::{collect_function_locals, extract_params};
use super::super::shapes::{ShapeTable, long_script_functions_in_tree, serialize_body_key_with_complexity, table_for};
use super::{MAX_DEPTH, ScriptEmitter};

const CASES: &[(&str, Language, &str, bool)] = &[
    (
        "flat_six_non_qualifying",
        Language::TypeScript,
        "function flatSix() { const a = 1; const b = 2; const c = 3; const d = 4; const e = 5; return a + b + c + d + e; }",
        false,
    ),
    (
        "flat_eight_qualifying",
        Language::TypeScript,
        "function flatEight() { const a = 1; const b = 2; const c = 3; const d = 4; const e = 5; const f = 6; const g = 7; return a + b + c + d + e + f + g; }",
        true,
    ),
    (
        "branched_with_comments_and_ts_types",
        Language::TypeScript,
        "function branched(x: number, y?: string): number { // leading\n if (x > 0) { /* block */ const a: number = 1; const b = a + x; const c = (y as string)?.length ?? 0; return b + c; } return 0; }",
        true,
    ),
    (
        "nested_arrow_boundary",
        Language::TypeScript,
        "function nestedArrow(x: number) { const a = 1; const b = 2; const c = 3; const d = 4; const inner = (v: number) => { if (v > 0) { return v; } return 0; }; return a + b + c + d + inner(x); }",
        false,
    ),
    (
        "nested_function_declaration_js",
        Language::JavaScript,
        "function outerFn(items) { let sum = 0; function helper(n) { if (n > 2) { return n * 2; } return n; } for (const x of items) { sum += helper(x); } const done = sum > 0; const label = done ? 'yes' : 'no'; return { sum, label }; }",
        true,
    ),
    (
        "nested_class_boundary",
        Language::TypeScript,
        "function withClass() { const a = 1; const b = 2; const c = 3; const d = 4; const e = 5; class Inner { count = 0; run(x: number) { if (x > 0) { return x; } return this.count; } } return a + b + c + d + e + new Inner().run(1); }",
        false,
    ),
    (
        "named_class_inheritance_qualifying",
        Language::TypeScript,
        "function classQualifies(flag: boolean) { const base = 1; class Base { v = 1; } class Child extends Base { get() { return this.v; } } if (flag) { const inst = new Child(); const x = inst.get(); return base + x; } const z = 0; return z; }",
        true,
    ),
    (
        "jsx_tags_attrs_fragments_expressions",
        Language::Tsx,
        concat!(
            "function View({ title, items, flag }: { title: string; items: string[]; flag: boolean }) { ",
            "const a = 1; const b = 2; const c = 3; ",
            "const el = flag ? <div className='box' data-id={a}><span>{title}</span><hr /></div> ",
            ": <>{items.map((item) => <li key={item}>{item}</li>)}</>; ",
            "const extra = b + c; return el; }",
        ),
        true,
    ),
    (
        "member_chains_optional_chaining",
        Language::TypeScript,
        "function chains(root: any) { const a = root?.user?.profile?.name; const b = root?.items?.[0]?.value; const c = a?.trim?.().toLowerCase(); const d = b ?? 0; const e = c ? d + 1 : d - 1; const f = e * 2; return f; }",
        true,
    ),
    (
        "object_literals_and_shorthand",
        Language::TypeScript,
        "function objects(alpha: number, beta: number) { const gamma = alpha + beta; const delta = alpha - beta; const epsilon = gamma * delta; const zeta = epsilon > 0 ? gamma : delta; const out = { alpha, beta, gamma, nested: { delta, epsilon, zeta } }; return out; }",
        true,
    ),
    (
        "destructuring_var_declarators",
        Language::TypeScript,
        "function destructure(input: { x: number; y?: number; rest?: number[] }) { const { x, y = 2, rest = [] } = input; const [first = 0, ...tail] = rest; const { a, b } = { a: x + first, b: y + tail.length }; let total = a + b; if (total > 10) { total = 10; } return total; }",
        true,
    ),
    (
        "for_for_of_for_in_loops",
        Language::JavaScript,
        "function loops(arr, obj) { let total = 0; for (let i = 0; i < arr.length; i++) { total += arr[i]; } for (const item of arr) { total += item; } for (const key in obj) { total += key.length; } const result = total; return result; }",
        true,
    ),
    (
        "try_catch_finally",
        Language::TypeScript,
        "function withTry(fn: () => number) { let out = 0; try { const v = fn(); out = v + 1; } catch (err) { const msg = String(err); out = msg.length; } finally { const done = true; out += done ? 0 : 1; } return out; }",
        true,
    ),
    (
        "switch_case_default",
        Language::TypeScript,
        "function withSwitch(kind: string) { let n = 0; switch (kind) { case 'a': { const x = 1; n = x; break; } case 'b': n = 2; break; default: n = 3; break; } const y = n + 1; const z = y * 2; return z; }",
        true,
    ),
    (
        "template_strings_nested_ternaries",
        Language::TypeScript,
        "function templates(a: number, b: string) { const c = `hello ${b}`; const d = `${c}:${a > 0 ? 'pos' : 'neg'}`; const e = a === 0 ? 'zero' : a > 0 ? `${d}!` : `${d}?`; const f = e.length; const g = f + 1; return g; }",
        true,
    ),
    (
        "generator_and_anonymous_class_js",
        Language::JavaScript,
        "function* gen(limit) { let i = 0; const Cls = class { val() { return 1; } }; const inst = new Cls(); while (i < limit) { yield i + inst.val(); i++; } const done = i; return done; }",
        true,
    ),
];

fn prepare_emitter<'a>(
    emitter: &mut ScriptEmitter<'a>,
    text: &'a str,
    table: &'static ShapeTable,
    function: Node<'a>,
    body: Node<'a>,
    fused: bool,
) -> usize {
    let (param_names, header) = extract_params(text, function, table);
    if fused {
        emitter.reset_fused(&header);
    } else {
        emitter.reset(&header);
    }
    let params: FxHashMap<&str, usize> = param_names.iter().enumerate().map(|(i, n)| (*n, i)).collect();
    let locals = collect_function_locals(text, body, table)
        .into_iter()
        .filter(|n| !params.contains_key(n))
        .collect();
    emitter.push_scope(params, locals, None)
}

fn standalone_run(
    text: &str,
    table: &'static ShapeTable,
    function: Node<'_>,
    body: Node<'_>,
) -> (String, bool, String) {
    let (exact_hash, qualified) = serialize_body_key_with_complexity(body, text.as_bytes(), table);
    let mut emitter = ScriptEmitter::new(text, table);
    let scope = prepare_emitter(&mut emitter, text, table, function, body, false);
    emitter.emit(body, Some(scope), true, 0);
    (exact_hash, qualified, emitter.out.hash())
}

fn fused_run(
    text: &str,
    table: &'static ShapeTable,
    function: Node<'_>,
    body: Node<'_>,
    start_depth: usize,
) -> (String, bool, String) {
    let mut emitter = ScriptEmitter::new(text, table);
    let scope = prepare_emitter(&mut emitter, text, table, function, body, true);
    emitter.emit(body, Some(scope), true, start_depth);
    let (exact_hash, qualified) = emitter.finish_exact();
    (exact_hash, qualified, emitter.out.hash())
}

#[test]
fn fused_walk_matches_standalone_bit_for_bit() {
    for &(name, language, source, expected_qualified) in CASES {
        let tree = parse_tree(language, source.as_bytes()).expect("parse");
        let table = table_for(language);
        let longs = long_script_functions_in_tree(tree.root_node(), table);
        assert!(!longs.is_empty(), "expected long function in case {name}");
        for (function, body) in longs {
            let expected = standalone_run(source, table, function, body);
            let actual = fused_run(source, table, function, body, 0);
            assert_eq!(actual.0, expected.0, "exact_hash mismatch in case {name}");
            assert_eq!(actual.1, expected.1, "qualified mismatch in case {name}");
            assert_eq!(actual.1, expected_qualified, "unexpected qualified in case {name}");
            assert_eq!(actual.2, expected.2, "structural_hash mismatch in case {name}");
        }
    }
}

#[test]
fn fused_walk_matches_beyond_max_depth() {
    let (_, language, source, _) = CASES[2];
    let tree = parse_tree(language, source.as_bytes()).expect("parse");
    let table = table_for(language);
    let (function, body) = long_script_functions_in_tree(tree.root_node(), table)[0];
    let (exact_expected, qualified_expected) = serialize_body_key_with_complexity(body, source.as_bytes(), table);
    let (exact_actual, qualified_actual, structural_actual) = fused_run(source, table, function, body, MAX_DEPTH + 1);
    assert_eq!(exact_actual, exact_expected);
    assert_eq!(qualified_actual, qualified_expected);
    assert!(!structural_actual.is_empty());
}
