use crate::engine::workers::filter_graph_findings;
use crate::reports::findings::{Finding, Severity};

#[test]
fn changed_scope_only_drops_unchanged_graph_findings() {
    let code = |path, id| Finding::code(path, 1, id, Severity::Error, "example");
    let mut findings = vec![
        code("a.rs", "DEP-3"),
        code("b.rs", "DEP-3"),
        code("b.rs", "STR-10"),
        Finding::verification("b.rs", 1, "DEP-3", Severity::Error, "gap"),
    ];
    let mut expected = findings.clone();
    expected.remove(1);
    filter_graph_findings(&["a.rs".into()], Some(&["a.rs".into(), "b.rs".into()]), &mut findings);
    assert_eq!(findings, expected);
}
