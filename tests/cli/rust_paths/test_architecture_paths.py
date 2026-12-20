from pathlib import Path

import pytest

from tests.cli.rust_paths.harness import assert_positive_matrix, run_rust_check, write_crate
from tests.conftest import parsed_report, run_rust

ARCHITECTURE = {
    "DEP-12": "src/orphan.rs",
    "DEP-13": "src/client_a.rs",
    "DEP-14": "src/routes.rs",
    "DEP-15": "src/client_a.rs",
}

ROUTER_SOURCE = (
    "use axum::{Router, routing::get};\n"
    'fn list_a() -> &\'static str { "a" }\n'
    'fn list_b() -> &\'static str { "b" }\n'
    "pub fn app() -> Router {\n"
    "    Router::new()\n"
    '        .route("/api/v1/items", get(list_a))\n'
    '        .route("/api/v1/items", get(list_b))\n'
    "}\n"
)


def test_dead_modules_contracts_parity_and_declared_deps(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    write_crate(
        tmp_path,
        {
            "src/lib.rs": "pub mod client_a;\npub mod client_b;\npub mod routes;\n",
            "src/orphan.rs": "pub fn unused(v: u64) -> u64 { v + 1 }\n",
            "src/client_a.rs": (
                "use serde::Deserialize;\n"
                "#[derive(Deserialize)]\n"
                "pub struct Order { pub id: u64 }\n"
                'pub fn fetch_a(client: &Client) { client.get("/api/v1/orders"); }\n'
            ),
            "src/client_b.rs": 'pub fn fetch_b(client: &Client) { client.get("/api/v1/orders"); }\n',
            "src/routes.rs": ROUTER_SOURCE,
        },
    )
    code, report = run_rust_check(tmp_path, monkeypatch)
    assert code == 1
    assert_positive_matrix(report, ARCHITECTURE)


def test_route_facts_survive_cache_and_track_source_edits(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, isolated_result_cache: Path
) -> None:
    write_crate(tmp_path, {"src/routes.rs": ROUTER_SOURCE})
    monkeypatch.chdir(tmp_path)
    args = ("release", "check", "src", "--json", "--only", "DEP-14")
    uncached = run_rust(*args, "--no-cache")
    assert_positive_matrix(parsed_report(uncached[1]), {"DEP-14": "src/routes.rs"})
    run_rust("release", "check", "src")
    assert list(isolated_result_cache.glob("outcomes-*.bin"))
    assert run_rust(*args) == uncached
    assert run_rust(*args) == uncached
    (tmp_path / "src/routes.rs").write_text(ROUTER_SOURCE.replace("/items", "/orders", 1), encoding="utf-8")
    code, output = run_rust(*args)
    assert code == 0
    assert parsed_report(output)["findings"] == []
