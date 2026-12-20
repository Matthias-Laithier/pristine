from pathlib import Path

import pytest

from tests.cli.rust_paths.harness import assert_positive_matrix, run_rust_check, write_crate

IMPORTS = {"DEP-3": "src/cycle/a.rs", "DEP-6": "src/alpha/a.rs", "DEP-8": "src/orders/caller.rs"}
CONTRACTS = {"DEP-7": "src/domain/model.rs", "DEP-9": "src/hub/orchestrator.rs", "DEP-10": "src/one.rs"}

LAYER_CONTRACT = 'layers = ["api", "domain"]\n'


def _leaf_files(count: int) -> dict[str, str]:
    mods = "\n".join(f"pub mod m{index:02d};" for index in range(1, count + 1))
    files = {"src/leaves/mod.rs": f"{mods}\n"}
    for index in range(1, count + 1):
        files[f"src/leaves/m{index:02d}.rs"] = f"pub fn f{index:02d}() -> u64 {{ {index} }}\n"
    return files


def _hub_source(count: int) -> str:
    imports = "\n".join(f"use crate::leaves::m{index:02d}::f{index:02d};" for index in range(1, count + 1))
    terms = " + ".join(f"f{index:02d}()" for index in range(1, count + 1))
    return f"{imports}\npub fn total() -> u64 {{\n    {terms}\n}}\n"


def test_cycles_direction_and_facades(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    write_crate(
        tmp_path,
        {
            "src/lib.rs": "pub mod alpha;\npub mod beta;\npub mod cycle;\npub mod orders;\npub mod payments;\n",
            "src/cycle/mod.rs": "pub mod a;\npub mod b;\n",
            "src/cycle/a.rs": "use crate::cycle::b::second;\npub fn first(v: u64) -> u64 { second(v) }\n",
            "src/cycle/b.rs": "use crate::cycle::a::first;\npub fn second(v: u64) -> u64 { first(v) }\n",
            "src/alpha/mod.rs": "pub mod a;\npub mod d;\n",
            "src/alpha/a.rs": "use crate::beta::b::step;\npub fn run(v: u64) -> u64 { step(v) }\n",
            "src/alpha/d.rs": "pub fn leaf(v: u64) -> u64 { v + 1 }\n",
            "src/beta/mod.rs": "pub mod b;\npub mod c;\n",
            "src/beta/b.rs": "pub fn step(v: u64) -> u64 { v + 2 }\n",
            "src/beta/c.rs": "use crate::alpha::d::leaf;\npub fn back(v: u64) -> u64 { leaf(v) }\n",
            "src/payments/mod.rs": "mod secret;\npub use self::secret::charge;\n",
            "src/payments/secret.rs": "pub fn charge(v: u64) -> u64 { v }\n",
            "src/orders/mod.rs": "pub mod caller;\n",
            "src/orders/caller.rs": "use crate::payments::secret::charge;\npub fn pay(v: u64) -> u64 { charge(v) }\n",
        },
    )
    code, report = run_rust_check(tmp_path, monkeypatch)
    assert code == 1
    assert_positive_matrix(report, IMPORTS)


def test_contract_fan_out_and_singletons(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    files = {
        "pristine.toml": LAYER_CONTRACT,
        "src/lib.rs": "pub mod api;\npub mod domain;\npub mod hub;\npub mod leaves;\npub mod one;\npub mod two;\n",
        "src/api/mod.rs": "pub mod handler;\n",
        "src/api/handler.rs": "pub fn serve() -> u64 { 1 }\n",
        "src/domain/mod.rs": "pub mod model;\n",
        "src/domain/model.rs": "use crate::api::handler::serve;\npub fn build() -> u64 { serve() }\n",
        "src/hub/mod.rs": "pub mod orchestrator;\n",
        "src/hub/orchestrator.rs": _hub_source(13),
        "src/one.rs": "pub fn make() -> reqwest::Client { reqwest::Client::new() }\n",
        "src/two.rs": "pub fn make() -> reqwest::Client { reqwest::Client::new() }\n",
        **_leaf_files(13),
    }
    write_crate(tmp_path, files)
    code, report = run_rust_check(tmp_path, monkeypatch)
    assert code == 1
    assert_positive_matrix(report, CONTRACTS)
