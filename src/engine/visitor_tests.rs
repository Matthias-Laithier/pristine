use std::collections::BTreeSet;

use super::VisitorPlan;
use crate::checks::registry::{direct_file_checks_for, file_checks_for, file_visitors_for};
use crate::engine::plan::FilePlan;
use crate::reports::findings::Finding;
use crate::syntax::{Language, ParsedFile};

fn normalize(mut findings: Vec<Finding>) -> Vec<(String, usize, String, String)> {
    findings.sort_by(|left, right| {
        left.check_id
            .cmp(&right.check_id)
            .then_with(|| left.line.cmp(&right.line))
            .then_with(|| left.message.cmp(&right.message))
    });
    findings
        .into_iter()
        .map(|f| (f.check_id, f.line, f.severity.as_str().to_string(), f.message))
        .collect()
}

fn assert_visitor_matches_standalone(path: &str, language: Language, source: &str) {
    let parsed = ParsedFile::parse(path.to_string(), language, source.to_string(), false).unwrap();
    assert!(!parsed.root().has_error(), "syntax error in fixture {path}");
    let mut batched = Vec::new();
    VisitorPlan::for_all(language).run(&parsed, &mut batched);
    let standalone: Vec<Finding> = file_visitors_for(language)
        .iter()
        .flat_map(|check| (check.run)(&parsed))
        .collect();
    assert_eq!(normalize(batched), normalize(standalone), "mismatch for {path}");
}

#[test]
fn registry_partitions_direct_and_visitor_checks_without_overlap_or_loss() {
    for language in [
        Language::Python,
        Language::TypeScript,
        Language::Tsx,
        Language::JavaScript,
        Language::Rust,
    ] {
        let all: BTreeSet<&str> = file_checks_for(language).iter().map(|c| c.check_id).collect();
        let direct: BTreeSet<&str> = direct_file_checks_for(language).iter().map(|c| c.check_id).collect();
        let visitors: BTreeSet<&str> = file_visitors_for(language).iter().map(|c| c.check_id).collect();
        assert!(direct.is_disjoint(&visitors), "overlap for {language:?}");
        assert_eq!(&direct | &visitors, all, "missing check for {language:?}");
        let mut plan = FilePlan::default();
        assert_eq!(plan.plan(language).visitors.len(), visitors.len());
    }
}

#[test]
fn requested_kinds_are_deduplicated_and_unselected_rules_incur_no_visitor_plan() {
    for language in [
        Language::Python,
        Language::TypeScript,
        Language::Tsx,
        Language::JavaScript,
        Language::Rust,
    ] {
        let kinds = &VisitorPlan::for_all(language).requested_kinds;
        let unique: BTreeSet<u16> = kinds.iter().copied().collect();
        assert_eq!(kinds.len(), unique.len(), "duplicate kinds for {language:?}");
        assert!(!kinds.is_empty(), "expected visitors for {language:?}");
    }
    let mut plan = FilePlan::default();
    plan.select(vec!["STR-1".into()], false);
    assert_eq!(plan.plan(Language::Rust).visitors.len(), 0);
    assert!(plan.plan(Language::Rust).visitors.requested_kinds.is_empty());

    plan.select(vec!["STR-26".into()], false);
    let py = plan.plan(Language::Python);
    assert!(py.direct.is_empty());
    let ids: Vec<&str> = py.visitors.visitors.iter().map(|c| c.check_id).collect();
    assert_eq!(ids, vec!["STR-26"]);
    assert_eq!(
        py.visitors.requested_kinds,
        &[crate::syntax::kind_id_for(Language::Python, "match_statement")]
    );
}

#[test]
fn python_and_rust_batched_visitors_match_standalone_runs() {
    let python_source = concat!(
        "# a regular comment\n# fmt: off\nfrom os import path as path\n",
        "def empty_fn():\n    \"\"\"doc only\"\"\"\n",
        "def stub_fn():\n    return 'TODO'\n",
        "def dispatch(x):\n    if x == 1:\n        return 1\n",
        "    elif x == 2:\n        return 2\n    elif x == 3:\n        return 3\n",
        "    match x:\n        case 1:\n            if True:\n",
        "                if True:\n                    if True:\n                        return 0\n",
    );
    assert_visitor_matches_standalone("src/sample.py", Language::Python, python_source);

    let rust_source = concat!(
        "// a regular comment\n#[allow(warnings)]\nuse crate::orders::Order as Order;\n",
        "fn empty_step() {}\nfn stub_step() -> usize { todo!() }\n",
        "fn wrap_item(x: u32) -> u32 { real_item(x) }\n",
        "fn flags(a: bool, b: bool, c: bool) { let _ = (a, b, c); }\n",
        "fn work(order_status: &str, items: &[i32]) -> usize {\n",
        "    flags(true, false, true);\n",
        "    let _ = match order_status { \"pending\" => 1, \"active\" => 2, \"closed\" => 3, _ => 0 };\n",
        "    if items.is_empty() { if true { if true { if true { return 0; } } } }\n",
        "    items.iter().collect::<Vec<_>>().len()\n}\n",
    );
    assert_visitor_matches_standalone("src/sample.rs", Language::Rust, rust_source);
}

#[test]
fn script_batched_visitors_match_standalone_runs() {
    let tsx_source = concat!(
        "// explain\nexport function Outer() {\n",
        "  function Inner() { return <div />; }\n  return <Inner />;\n}\n",
        "function stub() { return \"TODO\"; }\n",
        "function pick(code: number) {\n",
        "  switch (code) { case 1: return 'a'; case 2: return 'b'; case 3: return 'c'; default: return 'd'; }\n}\n",
    );
    assert_visitor_matches_standalone("src/Sample.tsx", Language::Tsx, tsx_source);

    let ts_source = concat!(
        "// explain\nexport function stub(): string { return \"TODO\"; }\n",
        "export function pick(code: number): string {\n",
        "  if (code === 1) { return 'a'; } else if (code === 2) { return 'b'; } else if (code === 3) { return 'c'; }\n",
        "  return 'd';\n}\n",
    );
    assert_visitor_matches_standalone("src/sample.ts", Language::TypeScript, ts_source);
}

#[test]
fn visitor_plan_handles_more_than_64_visitors_without_truncation() {
    let single = file_visitors_for(Language::Python)
        .iter()
        .copied()
        .find(|check| check.check_id == "STR-26")
        .unwrap();
    let many = vec![single; 70];
    let plan = VisitorPlan::build(Language::Python, many);
    assert_eq!(plan.len(), 70);
    let parsed = ParsedFile::parse(
        "src/small.py".into(),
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
fn visitor_plan_walks_directly_without_building_csr_and_matches_indexed_path() {
    let parsed = ParsedFile::parse(
        "src/small.py".into(),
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
        parsed.csr.get().is_none(),
        "direct visitor walk should not build CsrIndex"
    );
    assert_eq!(direct_findings.len(), 1);

    assert!(parsed.total_named() > 0);
    assert!(parsed.csr.get().is_some());
    let mut indexed_findings = Vec::new();
    plan.plan(Language::Python).visitors.run(&parsed, &mut indexed_findings);
    assert_eq!(normalize(direct_findings), normalize(indexed_findings));
}

#[test]
fn rust_semantics_builds_without_csr_and_resolves_scoped_uses() {
    let src = concat!(
        "use std::fs::File as F;\nfn a() { F::open(\"x\"); }\n",
        "fn b() { use crate::alt::F; F::open(\"y\"); }\n",
        "mod inner { fn c() { F::open(\"z\"); } }\nmod tests { fn t() {} }\n",
    );
    let parsed = ParsedFile::parse("src/lib.rs".into(), Language::Rust, src.into(), false).unwrap();
    let sem = parsed.rust_semantics();
    assert!(parsed.csr.get().is_none());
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
