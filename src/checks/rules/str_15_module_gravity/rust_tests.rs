use super::check_module_gravity_at;
use crate::checks::core::placement::common::test_support::fixture;

const BEFORE_INNER_CFG_TEST: &str = concat!(
    "pub fn before() -> u64 { super::sign() }\n",
    "mod unit_checks { #![cfg(test)] use super::*; fn t() {} }\n",
);
const AFTER_INNER_CFG_TEST: &str = concat!(
    "mod unit_checks { #![cfg(test)] use super::*; fn t() {} }\n",
    "pub fn after() -> u64 { super::sign() }\n",
);
const ORPHAN_INNER_CFG_TEST: &str = concat!(
    "pub fn solo() -> u64 { 1 }\n",
    "mod unit_checks { #![cfg(test)] fn t() { super::sign(); } }\n",
);

#[test]
fn flags_compilable_rust_submodule() {
    let bare_decl = [
        ("src/lib.rs", "pub mod orders;\npub mod shared;\n"),
        ("src/shared/mod.rs", "pub mod only_orders;\n"),
        ("src/shared/only_orders.rs", "pub fn quote(v: u64) -> u64 { v }\n"),
        ("src/orders/mod.rs", "pub mod run;\n"),
        (
            "src/orders/run.rs",
            "use crate::shared::only_orders::quote;\npub fn go(v: u64) -> u64 { quote(v) }\n",
        ),
    ];
    let (repo, paths) = fixture("gravity-rust-bare-mod", &bare_decl);
    let findings = check_module_gravity_at(&paths, repo.root());
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].path, "src/shared/only_orders.rs");
}

#[test]
fn respects_qualified_sibling_usage() {
    let qualified_sibling = [
        ("src/lib.rs", "pub mod orders;\npub mod shared;\n"),
        ("src/shared/mod.rs", "pub mod only_orders;\npub mod sibling;\n"),
        ("src/shared/only_orders.rs", "pub fn quote(v: u64) -> u64 { v }\n"),
        (
            "src/shared/sibling.rs",
            "pub fn wrap(v: u64) -> u64 { super::only_orders::quote(v) }\n",
        ),
        ("src/orders/mod.rs", "pub mod run;\n"),
        (
            "src/orders/run.rs",
            "use crate::shared::only_orders::quote;\npub fn go(v: u64) -> u64 { quote(v) }\n",
        ),
    ];
    let (repo, paths) = fixture("gravity-rust-qualified-sibling", &qualified_sibling);
    assert!(check_module_gravity_at(&paths, repo.root()).is_empty());
}

#[test]
fn crate_root_reexports_through_mod_barrel_are_exempt() {
    let reexported = [
        (
            "src/lib.rs",
            "pub mod backends;\npub mod service;\npub use backends::FsStore;\n",
        ),
        ("src/backends/mod.rs", "pub mod fs;\npub use fs::FsStore;\n"),
        ("src/backends/fs.rs", "pub struct FsStore;\n"),
        ("src/service/mod.rs", "pub mod run;\n"),
        (
            "src/service/run.rs",
            "use crate::backends::fs::FsStore;\npub fn open() -> FsStore { FsStore }\n",
        ),
    ];
    let (repo, paths) = fixture("gravity-rust-lib-reexport", &reexported);
    assert!(check_module_gravity_at(&paths, repo.root()).is_empty());
}

#[test]
fn inline_test_super_import_does_not_mask_gravity() {
    let files = [
        ("src/lib.rs", "pub mod auth;\npub mod billing;\n"),
        ("src/auth/mod.rs", "pub mod invoice_helper;\n"),
        (
            "src/auth/invoice_helper.rs",
            concat!(
                "pub fn rate() -> u64 { 20 }\n",
                "#[cfg(test)]\n",
                "mod tests {\n",
                "    use super::*;\n",
                "    #[test]\n",
                "    fn checks_rate() { assert_eq!(rate(), 20); }\n",
                "}\n",
            ),
        ),
        ("src/billing/mod.rs", "pub mod checkout;\n"),
        (
            "src/billing/checkout.rs",
            "use crate::auth::invoice_helper::rate;\npub fn total() -> u64 { rate() }\n",
        ),
    ];
    let (repo, paths) = fixture("gravity-rust-cfg-test-super", &files);
    let findings = check_module_gravity_at(&paths, repo.root());
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].path, "src/auth/invoice_helper.rs");
}

#[test]
fn super_super_foreign_call_does_not_count_as_local_affinity() {
    let files = [
        ("src/lib.rs", "pub mod auth;\npub mod billing;\n"),
        ("src/auth/mod.rs", "pub mod invoice_helper;\n"),
        (
            "src/auth/invoice_helper.rs",
            "pub fn rate() -> u64 { super::super::billing::checkout::fee() }\n",
        ),
        ("src/billing/mod.rs", "pub mod checkout;\n"),
        (
            "src/billing/checkout.rs",
            "use crate::auth::invoice_helper::rate;\npub fn fee() -> u64 { 5 }\npub fn total() -> u64 { rate() }\n",
        ),
    ];
    let (repo, paths) = fixture("gravity-rust-super-super", &files);
    let findings = check_module_gravity_at(&paths, repo.root());
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].path, "src/auth/invoice_helper.rs");
}

#[test]
fn nested_crate_parent_call_keeps_local_affinity() {
    let files = [
        ("src/lib.rs", "pub mod billing;\npub mod payments;\n"),
        ("src/payments/mod.rs", "pub mod auth;\n"),
        (
            "src/payments/auth/mod.rs",
            "pub mod verify;\npub fn sign() -> u64 { 1 }\n",
        ),
        (
            "src/payments/auth/verify.rs",
            "pub fn check() -> u64 { crate::payments::auth::sign() }\n",
        ),
        ("src/billing/mod.rs", "pub mod checkout;\n"),
        (
            "src/billing/checkout.rs",
            "use crate::payments::auth::verify::check;\npub fn run() -> u64 { check() }\n",
        ),
    ];
    let (repo, paths) = fixture("gravity-rust-nested-crate-parent", &files);
    assert!(check_module_gravity_at(&paths, repo.root()).is_empty());
}

#[test]
fn descendant_super_super_call_preserves_local_usage() {
    let files = [
        ("src/lib.rs", "pub mod auth;\npub mod billing;\n"),
        ("src/auth/mod.rs", "pub mod session;\npub mod sub;\n"),
        ("src/auth/session.rs", "pub fn open() -> u64 { 1 }\n"),
        ("src/auth/sub/mod.rs", "pub mod child;\n"),
        (
            "src/auth/sub/child.rs",
            "pub fn run() -> u64 { super::super::session::open() }\n",
        ),
        ("src/billing/mod.rs", "pub mod checkout;\n"),
        (
            "src/billing/checkout.rs",
            "use crate::auth::session::open;\npub fn go() -> u64 { open() }\n",
        ),
    ];
    let (repo, paths) = fixture("gravity-rust-descendant-super-super", &files);
    assert!(check_module_gravity_at(&paths, repo.root()).is_empty());
}

#[test]
fn inner_cfg_test_module_keeps_surrounding_production_tokens() {
    let files = [
        ("src/lib.rs", "pub mod auth;\npub mod billing;\n"),
        (
            "src/auth/mod.rs",
            "pub mod first;\npub mod last;\npub mod orphan;\npub fn sign() -> u64 { 1 }\n",
        ),
        ("src/auth/first.rs", BEFORE_INNER_CFG_TEST),
        ("src/auth/last.rs", AFTER_INNER_CFG_TEST),
        ("src/auth/orphan.rs", ORPHAN_INNER_CFG_TEST),
        ("src/billing/mod.rs", "pub mod checkout;\n"),
        (
            "src/billing/checkout.rs",
            "use crate::auth::first::before;\nuse crate::auth::last::after;\nuse crate::auth::orphan::solo;\npub fn run() -> u64 { before() + after() + solo() }\n",
        ),
    ];
    let (repo, paths) = fixture("gravity-rust-inner-cfg-test-mod", &files);
    let findings = check_module_gravity_at(&paths, repo.root());
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].path, "src/auth/orphan.rs");
}
