use super::*;
use crate::engine::workers::filter_graph_findings;
use crate::reports::findings::{Finding, Severity};

#[test]
fn file_plan_tracks_selector_and_edge_changes_between_requests() {
    let mut plan = FilePlan::default();
    let size = vec!["STR-1".to_string()];
    assert!(!plan.select(size.clone(), false).contains(Fact::Imports));
    let py_plan = plan.plan(Language::Python);
    assert_eq!((py_plan.direct.len(), py_plan.visitors.len()), (1, 0));
    assert!(plan.select(size, true).contains(Fact::Imports));
    assert_eq!(plan.plan(Language::Rust).direct[0].check_id, "STR-1");
    assert!(plan.select(vec!["DEP-14".into()], false).contains(Fact::RustBackend));
    let dep_py = plan.plan(Language::Python);
    assert!(dep_py.direct.is_empty() && dep_py.visitors.len() == 0);
    assert!(plan.select(vec![], false).contains(Fact::Clones));
    let all_rust = plan.plan(Language::Rust);
    assert!(all_rust.direct.len() + all_rust.visitors.len() > 1);
}

#[test]
fn selected_facts_include_graph_imports_and_triage_edges() {
    let graph = ["dep-14".into()];
    let file = ["STR-1".into()];
    assert!(needs_repository_graph(&[]) && needs_repository_graph(&graph));
    assert!(needs_repository_graph(&["DEP".into()]));
    assert!(!needs_repository_graph(&file));
    let needs = FactNeeds::for_selectors(&graph, false);
    assert!(needs.contains(Fact::RustBackend) && needs.contains(Fact::Imports));
    assert!(!needs.contains(Fact::Clones));
    assert!(!FactNeeds::for_selectors(&file, false).contains(Fact::Imports));
    assert!(FactNeeds::for_selectors(&file, true).contains(Fact::Imports));
    assert!(FactNeeds::for_selectors(&["STR".into()], false).contains(Fact::Clones));
}

#[test]
fn changed_scope_only_drops_unchanged_graph_findings() {
    let code = |path, id| Finding::code(path, 1, id, Severity::Warning, "example");
    let mut findings = vec![
        code("a.rs", "DEP-3"),
        code("b.rs", "DEP-3"),
        code("b.rs", "STR-10"),
        Finding::verification("b.rs", 1, "DEP-3", Severity::Warning, "gap"),
    ];
    let mut expected = findings.clone();
    expected.remove(1);
    filter_graph_findings(&["a.rs".into()], Some(&["a.rs".into(), "b.rs".into()]), &mut findings);
    assert_eq!(findings, expected);
}
