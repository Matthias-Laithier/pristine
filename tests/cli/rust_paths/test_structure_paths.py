from pathlib import Path

import pytest

from tests.cli.rust_paths.harness import assert_positive_matrix, run_rust_check, write_crate

CLONES = {"STR-10": "src/billing/exact.rs", "STR-22": "src/billing/exact.rs", "STR-23": "src/billing/exact.rs"}
LAYOUT = {
    "STR-9": "src/utils/helper.rs",
    "STR-12": "src/flat/alpha_a.rs",
    "STR-15": "src/shared/only_orders.rs",
    "STR-19": "src/shared/mixed.rs",
}

CLONE_BODY = (
    "    let mut total = 0;\n"
    "    if active {\n"
    "        total += base;\n"
    "    }\n"
    "    let fee = total + 5;\n"
    "    let tax = fee * 2;\n"
    "    let net = tax - 1;\n"
    "    let capped = net + base;\n"
    "    capped\n"
)

RENAMED_BODY = (
    "    let mut subtotal = 0;\n"
    "    if enabled {\n"
    "        subtotal += amount;\n"
    "    }\n"
    "    let charge = subtotal + 5;\n"
    "    let levy = charge * 2;\n"
    "    let final_val = levy - 1;\n"
    "    let bounded = final_val + amount;\n"
    "    bounded\n"
)

USER_STRUCT = "pub struct Account {\n    pub id: u64,\n    pub email: String,\n    pub tier: String,\n}\n"

MIXED_MODULE = (
    "pub fn price_order(v: u64) -> u64 { v + 1 }\n"
    "pub fn bill_order(v: u64) -> u64 { price_order(v) + 2 }\n"
    "pub fn pack_parcel(v: u64) -> u64 { v + 3 }\n"
    "pub fn ship_parcel(v: u64) -> u64 { pack_parcel(v) + 4 }\n"
)

LAYOUT_FIXTURE: dict[str, str] = {
    "src/lib.rs": "pub mod flat;\npub mod orders;\npub mod shared;\npub mod shipping;\npub mod utils;\n",
    "src/utils/mod.rs": "pub mod helper;\n",
    "src/utils/helper.rs": "pub fn scrub(v: u64) -> u64 { v }\n",
    "src/flat/mod.rs": "pub mod alpha_a;\npub mod alpha_b;\npub mod beta_a;\npub mod beta_b;\n",
    "src/flat/alpha_a.rs": "use crate::flat::alpha_b::step;\npub fn run(v: u64) -> u64 { step(v) }\n",
    "src/flat/alpha_b.rs": "pub fn step(v: u64) -> u64 { v + 1 }\n",
    "src/flat/beta_a.rs": "use crate::flat::beta_b::step;\npub fn run(v: u64) -> u64 { step(v) }\n",
    "src/flat/beta_b.rs": "pub fn step(v: u64) -> u64 { v + 2 }\n",
    "src/shared/mod.rs": "pub mod mixed;\npub mod only_orders;\n",
    "src/shared/mixed.rs": MIXED_MODULE,
    "src/shared/only_orders.rs": "pub fn quote(v: u64) -> u64 { v * 2 }\n",
    "src/orders/mod.rs": "pub mod run;\n",
    "src/orders/run.rs": (
        "use crate::shared::mixed::{bill_order, price_order};\n"
        "use crate::shared::only_orders::quote;\n"
        "pub fn execute(v: u64) -> u64 { quote(bill_order(price_order(v))) }\n"
    ),
    "src/shipping/mod.rs": "pub mod run;\n",
    "src/shipping/run.rs": (
        "use crate::shared::mixed::{pack_parcel, ship_parcel};\n"
        "pub fn dispatch(v: u64) -> u64 { ship_parcel(pack_parcel(v)) }\n"
    ),
}


def test_clones_and_duplicate_types(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    write_crate(
        tmp_path,
        {
            "src/lib.rs": "pub mod billing;\n",
            "src/billing/mod.rs": "pub mod exact;\npub mod invoice;\npub mod order;\n",
            "src/billing/invoice.rs": (
                f"{USER_STRUCT}pub fn settle_invoice(active: bool, base: i32) -> i32 {{\n{CLONE_BODY}}}\n"
            ),
            "src/billing/exact.rs": (
                f"{USER_STRUCT}pub fn settle_copy(active: bool, base: i32) -> i32 {{\n{CLONE_BODY}}}\n"
            ),
            "src/billing/order.rs": (f"pub fn settle_order(enabled: bool, amount: i32) -> i32 {{\n{RENAMED_BODY}}}\n"),
        },
    )
    code, report = run_rust_check(tmp_path, monkeypatch)
    assert code == 1
    assert_positive_matrix(report, CLONES)


def test_layout_cohesion_and_gravity(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    write_crate(tmp_path, LAYOUT_FIXTURE)
    code, report = run_rust_check(tmp_path, monkeypatch)
    assert code == 1
    assert_positive_matrix(report, LAYOUT)


def test_gravity_preserves_qualified_local_rust_references(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    write_crate(
        tmp_path,
        {
            "src/lib.rs": "pub mod billing;\npub mod shared;\n",
            "src/shared/mod.rs": (
                "pub mod in_parent;\npub mod in_sibling;\npub mod sibling;\n"
                "pub fn from_parent(v: u64) -> u64 { in_parent::calc(v) }\n"
            ),
            "src/shared/in_parent.rs": "pub fn calc(v: u64) -> u64 { v + 1 }\n",
            "src/shared/in_sibling.rs": "pub fn calc(v: u64) -> u64 { v + 2 }\n",
            "src/shared/sibling.rs": "pub fn wrap(v: u64) -> u64 { super::in_sibling::calc(v) }\n",
            "src/billing/mod.rs": "pub mod run;\n",
            "src/billing/run.rs": (
                "use crate::shared::in_parent;\n"
                "use crate::shared::in_sibling;\n"
                "pub fn total(v: u64) -> u64 { in_parent::calc(v) + in_sibling::calc(v) }\n"
            ),
        },
    )
    code, report = run_rust_check(tmp_path, monkeypatch, "--only", "STR-15")
    assert code == 0
    assert report["findings"] == []
