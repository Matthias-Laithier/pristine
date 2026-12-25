use std::collections::BTreeSet;

use super::VisitorPlan;
use crate::checks::registry::{direct_file_checks_for, file_checks_for, file_visitors_for};
use crate::engine::plan::FilePlan;
use crate::reports::findings::Finding;
use crate::syntax::index::{CsrIndex, build_csr_index};
use crate::syntax::{Language, NodeRef, ParsedFile};

const ALL: [Language; 5] = [
    Language::Python,
    Language::TypeScript,
    Language::Tsx,
    Language::JavaScript,
    Language::Rust,
];

fn normalize(mut findings: Vec<Finding>) -> Vec<(String, usize, String, String)> {
    findings.sort_by(|l, r| (l.check_id.as_str(), l.line, &l.message).cmp(&(r.check_id.as_str(), r.line, &r.message)));
    findings
        .into_iter()
        .map(|f| (f.check_id, f.line, f.severity.as_str().to_string(), f.message))
        .collect()
}

fn assert_visitor_matches_standalone(path: &str, language: Language, source: &str) {
    let parsed = ParsedFile::parse(path.into(), language, source.into(), false).unwrap();
    assert!(!parsed.root().has_error(), "syntax error in fixture {path}");
    let mut batched = Vec::new();
    VisitorPlan::for_all(language).run(&parsed, &mut batched);
    let standalone: Vec<_> = file_visitors_for(language)
        .iter()
        .flat_map(|c| (c.run)(&parsed))
        .collect();
    assert_eq!(normalize(batched), normalize(standalone), "mismatch for {path}");
}

fn assert_fused_csr_matches(path: &str, language: Language, source: &str) {
    let fused = ParsedFile::parse(path.into(), language, source.into(), false).unwrap();
    VisitorPlan::for_all(language).run(&fused, &mut Vec::new());
    assert!(fused.has_csr(), "expected fused walk to seed CSR for {path}");
    let ref_file = ParsedFile::parse(path.into(), language, source.into(), false).unwrap();
    let kind_count = ref_file.tree.language().node_kind_count();
    let (kind_offsets, flat_refs) = build_csr_index(&mut ref_file.tree.walk(), kind_count);
    ref_file.install_csr(CsrIndex {
        kind_offsets,
        flat_refs,
    });
    let (a, b) = (fused.csr.get().unwrap(), ref_file.csr.get().unwrap());
    assert_eq!(a.kind_offsets, b.kind_offsets, "offsets mismatch for {path}");
    let spans = |refs: &[NodeRef]| refs.iter().map(|r| (r.start, r.end, r.preorder)).collect::<Vec<_>>();
    assert_eq!(spans(&a.flat_refs), spans(&b.flat_refs), "refs mismatch for {path}");
}

#[test]
fn registry_partitions_direct_and_visitor_checks_without_overlap_or_loss() {
    for language in ALL {
        let all: BTreeSet<&str> = file_checks_for(language).iter().map(|c| c.check_id).collect();
        let direct: BTreeSet<&str> = direct_file_checks_for(language).iter().map(|c| c.check_id).collect();
        let visitors: BTreeSet<&str> = file_visitors_for(language).iter().map(|c| c.check_id).collect();
        assert!(direct.is_disjoint(&visitors), "overlap for {language:?}");
        assert_eq!(&direct | &visitors, all, "missing check for {language:?}");
        assert_eq!(FilePlan::default().plan(language).visitors.len(), visitors.len());
    }
}

#[test]
fn requested_kinds_are_deduplicated_and_unselected_rules_incur_no_visitor_plan() {
    for language in ALL {
        let kinds = &VisitorPlan::for_all(language).requested_kinds;
        assert_eq!(kinds.len(), kinds.iter().copied().collect::<BTreeSet<_>>().len());
        assert!(!kinds.is_empty(), "expected visitors for {language:?}");
    }
    let mut plan = FilePlan::default();
    plan.select(vec!["STR-1".into()], false);
    assert_eq!(plan.plan(Language::Rust).visitors.len(), 0);
    assert!(plan.plan(Language::Rust).visitors.requested_kinds.is_empty());
    plan.select(vec!["STR-26".into()], false);
    let py = plan.plan(Language::Python);
    assert!(py.direct.is_empty());
    assert_eq!(
        py.visitors.visitors.iter().map(|c| c.check_id).collect::<Vec<_>>(),
        vec!["STR-26"]
    );
    assert_eq!(
        py.visitors.requested_kinds,
        &[crate::syntax::kind_id_for(Language::Python, "match_statement")]
    );
}

#[test]
fn python_and_rust_batched_visitors_match_standalone_runs() {
    let py = "# c\n# fmt: off\nfrom os import path as path\ndef empty_fn():\n    \"\"\"doc\"\"\"\ndef stub_fn():\n    return 'TODO'\ndef d(x):\n    if x == 1:\n        return 1\n    elif x == 2:\n        return 2\n    elif x == 3:\n        return 3\n    match x:\n        case 1:\n            if True:\n                if True:\n                    if True:\n                        return 0\n";
    assert_visitor_matches_standalone("src/sample.py", Language::Python, py);
    let rs = "// c\n#[allow(warnings)]\nuse crate::o::O as O;\nfn empty() {}\nfn stub() -> usize { todo!() }\nfn wrap(x: u32) -> u32 { real(x) }\nfn flags(a: bool, b: bool, c: bool) { let _ = (a, b, c); }\nfn w(s: &str, items: &[i32]) -> usize {\n    flags(true, false, true);\n    let _ = match s { \"a\" => 1, \"b\" => 2, \"c\" => 3, _ => 0 };\n    if items.is_empty() { if true { if true { if true { return 0; } } } }\n    items.iter().collect::<Vec<_>>().len()\n}\n";
    assert_visitor_matches_standalone("src/sample.rs", Language::Rust, rs);
}

#[test]
fn script_batched_visitors_match_standalone_runs() {
    let tsx = "// c\nexport function Outer() { function Inner() { return <div />; } return <Inner />; }\nfunction stub() { return \"TODO\"; }\nfunction pick(c: number) { switch (c) { case 1: return 'a'; case 2: return 'b'; case 3: return 'c'; default: return 'd'; } }\n";
    assert_visitor_matches_standalone("src/Sample.tsx", Language::Tsx, tsx);
    let ts = "// c\nexport function stub(): string { return \"TODO\"; }\nexport function pick(c: number): string { if (c === 1) { return 'a'; } else if (c === 2) { return 'b'; } else if (c === 3) { return 'c'; } return 'd'; }\n";
    assert_visitor_matches_standalone("src/sample.ts", Language::TypeScript, ts);
}

#[test]
fn visitor_plan_handles_more_than_64_visitors_without_truncation() {
    let single = file_visitors_for(Language::Python)
        .iter()
        .copied()
        .find(|c| c.check_id == "STR-26")
        .unwrap();
    let plan = VisitorPlan::build(Language::Python, vec![single; 70]);
    assert_eq!(plan.len(), 70);
    let parsed = ParsedFile::parse(
        "src/s.py".into(),
        Language::Python,
        "match x:\n    case _: pass\n".into(),
        false,
    )
    .unwrap();
    let mut findings = Vec::new();
    plan.run(&parsed, &mut findings);
    assert_eq!(findings.len(), 70);
}

#[test]
fn visitor_plan_seeds_csr_in_single_walk_and_matches_indexed_path() {
    let parsed = ParsedFile::parse(
        "src/s.py".into(),
        Language::Python,
        "match x:\n    case _: pass\n".into(),
        false,
    )
    .unwrap();
    let mut plan = FilePlan::default();
    plan.select(vec!["STR-26".into()], false);
    let mut direct_findings = Vec::new();
    plan.plan(Language::Python).visitors.run(&parsed, &mut direct_findings);
    assert!(
        parsed.has_csr(),
        "direct visitor walk should seed CsrIndex in the same pass"
    );
    assert_eq!(direct_findings.len(), 1);
    assert!(parsed.total_named() > 0);
    let mut indexed_findings = Vec::new();
    plan.plan(Language::Python).visitors.run(&parsed, &mut indexed_findings);
    assert_eq!(normalize(direct_findings), normalize(indexed_findings));
}

#[test]
fn fused_walk_csr_matches_standalone_build_csr_for_all_languages() {
    assert_fused_csr_matches(
        "a.py",
        Language::Python,
        "def f(x):\n    if x:\n        return [i for i in range(x)]\n    return None\n",
    );
    assert_fused_csr_matches(
        "a.ts",
        Language::TypeScript,
        "export function f(x: number): number { return x > 0 ? x + 1 : 0; }\n",
    );
    assert_fused_csr_matches(
        "a.tsx",
        Language::Tsx,
        "export function C({ a }: { a: string }) { return <div title={a}>{a}</div>; }\n",
    );
    assert_fused_csr_matches(
        "a.js",
        Language::JavaScript,
        "function f(xs) { return xs.filter(Boolean).map((x) => x + 1); }\n",
    );
    assert_fused_csr_matches(
        "a.rs",
        Language::Rust,
        "fn f(x: Option<i32>) -> i32 { match x { Some(v) => v + 1, None => 0 } }\n",
    );
}

#[test]
fn rust_semantics_builds_without_csr_and_resolves_scoped_uses() {
    let src = "use std::fs::File as F;\nfn a() { F::open(\"x\"); }\nfn b() { use crate::alt::F; F::open(\"y\"); }\nmod inner { fn c() { F::open(\"z\"); } }\nmod tests { fn t() {} }\n";
    let parsed = ParsedFile::parse("src/lib.rs".into(), Language::Rust, src.into(), false).unwrap();
    let sem = parsed.rust_semantics();
    assert!(!parsed.has_csr());
    assert!(sem.has_mod_item && sem.has_use_as_clause && sem.tests_mod_ranges.len() == 1);
    let calls: Vec<_> = parsed
        .all_named_nodes()
        .into_iter()
        .filter(|n| n.kind() == "call_expression")
        .collect();
    assert_eq!(sem.lookup_use(calls[0], "F"), Some("std::fs::File"));
    assert_eq!(sem.lookup_use(calls[1], "F"), Some("crate::alt::F"));
    assert_eq!(sem.lookup_use(calls[2], "F"), None);
}
