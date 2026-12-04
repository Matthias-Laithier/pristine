from pristine.imports.edges import ImportEdge
from pristine.reports.findings import Finding, Severity
from pristine.reports.triage import ranked_files, ranked_files_topological


def _finding(path: str, check_id: str = "STR-4", line: int = 1) -> Finding:
    return Finding(path, line, check_id, Severity.ERROR, f"{check_id} in {path}")


def test_ranked_files_default_preserves_density_ordering() -> None:
    findings = [
        _finding("a.py", "STR-4"),
        _finding("b.py", "STR-1"),
        _finding("b.py", "STR-4"),
        _finding("c.py", "STR-2"),
        _finding("c.py", "STR-4"),
    ]
    edges = [ImportEdge("b.py", "a.py", 1), ImportEdge("c.py", "b.py", 1)]

    assert [entry.path for entry in ranked_files(findings)] == ["b.py", "c.py", "a.py"]
    assert [entry.path for entry in ranked_files(findings, edges=edges)] == ["b.py", "c.py", "a.py"]
    assert [entry.path for entry in ranked_files(findings, edges=None, order="topo")] == ["b.py", "c.py", "a.py"]


def test_topological_triage_orders_foundations_before_consumers() -> None:
    findings = [
        _finding("app.py", "STR-1"),
        _finding("app.py", "STR-2"),
        _finding("app.py", "STR-4"),
        _finding("service.py", "STR-2"),
        _finding("service.py", "STR-4"),
        _finding("core.py", "STR-4"),
    ]
    edges = [
        ImportEdge("app.py", "service.py", 1),
        ImportEdge("service.py", "core.py", 1),
    ]

    ordered = ranked_files_topological(findings, edges)
    assert [entry.path for entry in ordered] == ["core.py", "service.py", "app.py"]
    assert [entry.path for entry in ranked_files(findings, edges=edges, order="topo")] == [
        "core.py",
        "service.py",
        "app.py",
    ]


def test_topological_triage_breaks_layer_ties_by_in_degree_density_then_path() -> None:
    findings = [
        _finding("hub.py", "STR-4"),
        _finding("dense_base.py", "STR-1"),
        _finding("dense_base.py", "STR-4"),
        _finding("sparse_a.py", "STR-4"),
        _finding("sparse_b.py", "STR-4"),
        _finding("consumer_one.py", "STR-4"),
        _finding("consumer_two.py", "STR-4"),
    ]
    edges = [
        ImportEdge("consumer_one.py", "hub.py", 1),
        ImportEdge("consumer_one.py", "hub.py", 2),
        ImportEdge("consumer_two.py", "hub.py", 1),
        ImportEdge("consumer_one.py", "dense_base.py", 3),
        ImportEdge("consumer_one.py", "sparse_a.py", 4),
        ImportEdge("consumer_one.py", "sparse_b.py", 5),
        ImportEdge("hub.py", "hub.py", 1),
    ]

    ordered = ranked_files_topological(findings, edges)
    assert [entry.path for entry in ordered] == [
        "hub.py",
        "dense_base.py",
        "sparse_a.py",
        "sparse_b.py",
        "consumer_one.py",
        "consumer_two.py",
    ]


def test_topological_triage_condenses_cycles_and_preserves_transitive_order() -> None:
    findings = [
        _finding("leaf_app.py", "STR-1"),
        _finding("leaf_app.py", "STR-2"),
        _finding("cycle_a.py", "STR-4"),
        _finding("cycle_b.py", "STR-4"),
        _finding("foundation.py", "STR-4"),
    ]
    edges = [
        ImportEdge("leaf_app.py", "clean_bridge.py", 1),
        ImportEdge("clean_bridge.py", "cycle_a.py", 1),
        ImportEdge("cycle_a.py", "cycle_b.py", 1),
        ImportEdge("cycle_b.py", "cycle_a.py", 1),
        ImportEdge("cycle_b.py", "foundation.py", 2),
    ]

    ordered = ranked_files_topological(findings, edges)
    assert [entry.path for entry in ordered] == [
        "foundation.py",
        "cycle_a.py",
        "cycle_b.py",
        "leaf_app.py",
    ]


def test_topological_triage_handles_empty_inputs() -> None:
    assert ranked_files_topological([], [ImportEdge("a.py", "b.py", 1)]) == []
    findings = [_finding("b.py", "STR-4"), _finding("a.py", "STR-4")]
    assert [entry.path for entry in ranked_files_topological(findings, [])] == ["a.py", "b.py"]
