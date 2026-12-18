use super::check_facade_boundaries;
use crate::checks::composition::architecture_a::test_support::{check_tree, message_contains};
use crate::reports::findings::Severity;
const TS_TREE: &[(&str, &str)] = fixtures![
    "src/billing/index.ts" => "export { charge } from './service';\n",
    "src/billing/service.ts" => "import { tax } from './tax';\nexport const charge = () => tax;\n",
    "src/billing/tax.ts" => "export const tax = 1;\n",
    "src/orders/good.ts" => "import { charge } from '../billing';\nexport const ok = charge();\n",
    "src/orders/bad.ts" => "import { tax } from '../billing/tax';\nexport const bad = tax;\n",
];
const PYTHON_TREE: &[(&str, &str)] = fixtures![
    "pkg/__init__.py" => "",
    "pkg/billing/__init__.py" => "from pkg.billing import public_mod\nfrom pkg.billing.service import charge\n__all__ = ['charge', 'public_mod']\n",
    "pkg/billing/public_mod.py" => "VALUE = 1\n",
    "pkg/billing/service.py" => "from pkg.billing.tax import rate\ndef charge() -> int:\n    return rate\n",
    "pkg/billing/tax.py" => "rate = 2\n",
    "pkg/orders/good.py" => "from pkg.billing import charge, public_mod\ndef ok() -> int:\n    return charge() + public_mod.VALUE\n",
    "pkg/orders/bad.py" => "from pkg.billing.tax import rate\ndef bad() -> int:\n    return rate\n",
];
const ROOTS_TREE: &[(&str, &str)] = fixtures![
    "src/index.ts" => "export { item } from './item';\n",
    "src/item.ts" => "export const item = 1;\n",
    "src/orders/use.ts" => "import { item } from '../item';\nexport const out = item;\n",
    "pkg/__init__.py" => "from pkg.a import one\n__all__ = ['one']\n",
    "pkg/a.py" => "one = 1\n",
    "other/b.py" => "from pkg.a import one\ntwo = one\n",
];
const ROUTER_TREE: &[(&str, &str)] = fixtures![
    "src/routes/__root.tsx" => "export const Route = {};\n",
    "src/router.tsx" => "import { Route } from './routes/__root';\nexport const root = Route;\n",
];
const ALIAS_TREE: &[(&str, &str)] = fixtures![
    "pkg/__init__.py" => "",
    "pkg/billing/__init__.py" => "from pkg.billing.service import charge as bill\n__all__ = ['bill']\n",
    "pkg/billing/service.py" => "def charge() -> int:\n    return 1\n",
    "pkg/orders/good.py" => "from pkg.billing import bill\nX = bill\n",
    "pkg/orders/bad.py" => "from pkg.billing.service import charge\nY = charge\n",
];
const MULTIPLE_TREE: &[(&str, &str)] = fixtures![
    "src/billing/index.ts" => "export { tax } from './tax';\n",
    "src/billing/index.tsx" => "export { tax } from './tax';\n",
    "src/billing/tax.ts" => "export const tax = 1;\n",
    "src/orders/bad.ts" => "import { tax } from '../billing/tax';\nexport const bad = tax;\n",
];
const RUST_MOD_TREE: &[(&str, &str)] = fixtures![
    "src/lib.rs" => "pub mod billing;\npub mod orders;\n",
    "src/billing/mod.rs" => "mod tax;\npub use self::tax::Tax;\n",
    "src/billing/tax.rs" => "pub struct Tax;\n",
    "src/orders/good.rs" => "use crate::billing::Tax;\npub fn good() {}\n",
    "src/orders/bad.rs" => "use crate::billing::tax::Tax;\npub fn bad() {}\n",
];
const RUST_LIB_TREE: &[(&str, &str)] = fixtures![
    "src/package/lib.rs" => "mod billing;\npub use self::billing::Tax;\n",
    "src/package/billing.rs" => "pub struct Tax;\n",
    "src/orders/good.rs" => "use crate::package::Tax;\npub fn good() {}\n",
    "src/orders/bad.rs" => "use crate::package::billing::Tax;\npub fn bad() {}\n",
];
const RUST_REEXPORT_TREE: &[(&str, &str)] = fixtures![
    "src/package/mod.rs" => "mod parameters;\npub use self::parameters::{helper, parameters};\n",
    "src/package/parameters.rs" => "pub fn helper() {}\npub fn parameters() {}\n",
    "src/orders/good.rs" => "use crate::package::parameters;\npub fn good() { parameters(); }\n",
    "src/orders/bad.rs" => "use crate::package::parameters::helper;\npub fn bad() { helper(); }\n",
];
#[test]
fn flags_ts_facade_bypasses_and_prefers_the_sorted_last_candidate() {
    let findings = check_tree("dep8-ts", TS_TREE, check_facade_boundaries);
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].path, "src/orders/bad.ts");
    assert_eq!(findings[0].line, 1);
    assert_eq!(findings[0].severity, Severity::Error);
    assert!(message_contains(&findings, 0, "bypasses facade 'src/billing/index.ts'"));
    assert!(message_contains(&findings, 0, "'src/billing/tax.ts'"));
    let findings = check_tree("dep8-multiple", MULTIPLE_TREE, check_facade_boundaries);
    assert_eq!(findings.len(), 1);
    assert!(message_contains(
        &findings,
        0,
        "bypasses facade 'src/billing/index.tsx'"
    ));
}
#[test]
fn flags_python_facade_bypasses_and_honors_aliases() {
    for (label, tree) in [("dep8-python", PYTHON_TREE), ("dep8-python-alias", ALIAS_TREE)] {
        let findings = check_tree(label, tree, check_facade_boundaries);
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].path, "pkg/orders/bad.py");
        assert!(message_contains(
            &findings,
            0,
            "bypasses facade 'pkg/billing/__init__.py'"
        ));
    }
}
#[test]
fn flags_rust_facade_bypasses_for_mod_and_lib_files() {
    for (label, tree, facade) in [
        ("dep8-rust-mod", RUST_MOD_TREE, "src/billing/mod.rs"),
        ("dep8-rust-lib", RUST_LIB_TREE, "src/package/lib.rs"),
        ("dep8-rust-reexport", RUST_REEXPORT_TREE, "src/package/mod.rs"),
    ] {
        let findings = check_tree(label, tree, check_facade_boundaries);
        assert_eq!(findings.len(), 1, "{label}: {findings:?}");
        assert_eq!(findings[0].path, "src/orders/bad.rs");
        assert_eq!(findings[0].line, 1);
        assert_eq!(findings[0].severity, Severity::Error);
        assert!(message_contains(&findings, 0, &format!("bypasses facade '{facade}'")));
    }
}

#[test]
fn ignores_root_indexes_and_router_root_routes() {
    assert!(check_tree("dep8-roots", ROOTS_TREE, check_facade_boundaries).is_empty());
    assert!(check_tree("dep8-router", ROUTER_TREE, check_facade_boundaries).is_empty());
}
