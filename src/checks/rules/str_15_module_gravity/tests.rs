use super::check_module_gravity_at;
use super::graph::skipped_file;
use crate::checks::core::placement::common::test_support::fixture;

type File = (&'static str, &'static str);
type Files = &'static [File];

const SHARED_MATH: &str = "def total(amount: int) -> int:\n    return amount\n";
const BILLING_SERVICE: &str = "from src.shared.invoice_math import total\ndef run() -> int:\n    return total(5)\n";
const LIB_INDEX: &str = "export { formatTax } from './tax';\n";
const TAX: &str = "export const formatTax = (v: number) => String(v);\n";
const CHECKOUT: &str = "import { formatTax } from '../lib';\nexport const out = formatTax(1);\n";
const CHARGE: &str = "import { formatTax } from '../lib';\nexport const charge = formatTax(2);\n";
const AUTH_HELPER: &str = "export const taxRate = 0.2;\n";
const LOGIN: &str = "export const login = () => true;\n";
const AFFINITY_CHECKOUT: &str = "import { taxRate } from '../auth/invoice_helper';\nexport const rate = taxRate;\n";
const TOKENS: &str = "export const sign = () => 'tok';\n";
const SESSION: &str = "import { sign } from './tokens';\nexport const openSession = () => sign();\n";
const LOCAL_CHECKOUT: &str = "import { openSession } from '../auth/session';\nexport const s = openSession();\n";
const STRIPE: &str = "export const charge = () => 1;\n";
const MAILER: &str = "export const send = () => 1;\n";
const PAY: &str = "import { charge } from '../services/stripe';\nimport { send } from '../adapters/mailer';\nexport const paid = charge() + send();\n";
const GUIDE: &str = "export const guide = 'hi';\n";
const RENDER: &str = "import { guide } from '../catalog/guide';\nexport const out = guide;\n";

const SHARED_FILES: Files = &[
    ("src/shared/__init__.py", ""),
    ("src/shared/invoice_math.py", SHARED_MATH),
    ("src/billing/__init__.py", ""),
    ("src/billing/service.py", BILLING_SERVICE),
];
const AFFINITY_FILES: Files = &[
    ("src/auth/invoice_helper.ts", AUTH_HELPER),
    ("src/auth/login.ts", LOGIN),
    ("src/billing/checkout.ts", AFFINITY_CHECKOUT),
];
const BARREL_FILES: Files = &[
    ("src/lib/index.ts", LIB_INDEX),
    ("src/lib/tax.ts", TAX),
    ("src/orders/checkout.ts", CHECKOUT),
];
const LOCAL_FILES: Files = &[
    ("src/auth/tokens.ts", TOKENS),
    ("src/auth/session.ts", SESSION),
    ("src/billing/checkout.ts", LOCAL_CHECKOUT),
];
const EXEMPT_FILES: Files = &[
    ("src/services/stripe.ts", STRIPE),
    ("src/adapters/mailer.ts", MAILER),
    ("src/orders/pay.ts", PAY),
    ("src/catalog/guide.ts", GUIDE),
    ("src/cli/render.ts", RENDER),
];
const FLAG_CASES: &[(&str, Files, &str, &str)] = &[
    (
        "gravity-shared",
        SHARED_FILES,
        "src/shared/invoice_math.py",
        "in shared folder is only imported by 'src/billing'",
    ),
    (
        "gravity-affinity",
        AFFINITY_FILES,
        "src/auth/invoice_helper.ts",
        "never used locally",
    ),
];
const EXEMPT_CASES: &[(&str, Files)] = &[("gravity-local", LOCAL_FILES), ("gravity-exempt", EXEMPT_FILES)];

#[test]
fn flags_only_single_foreign_consumers() {
    for (label, files, path, message) in FLAG_CASES {
        let (repo, paths) = fixture(label, files);
        let findings = check_module_gravity_at(&paths, repo.root());
        assert_eq!(findings.len(), 1, "{label}");
        assert_eq!(findings[0].path, *path, "{label}");
        assert!(findings[0].message.contains(message), "{label}");
    }
}

#[test]
fn traces_through_script_barrels_and_allows_two_consumers() {
    let (repo, mut paths) = fixture("gravity-barrel", BARREL_FILES);
    let findings = check_module_gravity_at(&paths, repo.root());
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].path, "src/lib/tax.ts");
    repo.write("src/billing/charge.ts", CHARGE);
    paths.push("src/billing/charge.ts".to_string());
    assert!(check_module_gravity_at(&paths, repo.root()).is_empty());
}

#[test]
fn allows_local_edges_and_exempt_directories() {
    for (label, files) in EXEMPT_CASES {
        let (repo, paths) = fixture(label, files);
        if *label == "gravity-exempt" {
            repo.write("pristine.toml", "service_dirs = [\"adapters\"]\n");
        }
        assert!(check_module_gravity_at(&paths, repo.root()).is_empty(), "{label}");
    }
}

#[test]
fn rust_mod_edges_are_local_usage_and_roots_are_exempt() {
    let files = [
        (
            "src/readability_basic/mod.rs",
            "pub mod greppable_names;\npub const LOCAL: usize = greppable_names::CHECK;\n",
        ),
        (
            "src/readability_basic/greppable_names.rs",
            "pub const CHECK: usize = 1;\n",
        ),
        (
            "src/billing/consumer.rs",
            "use crate::readability_basic::greppable_names::CHECK;\npub const LOCAL: usize = CHECK;\n",
        ),
    ];
    let (repo, paths) = fixture("gravity-rust-mod", &files);
    assert!(check_module_gravity_at(&paths, repo.root()).is_empty());
    for name in ["mod.rs", "lib.rs", "main.rs", "registry.rs"] {
        assert!(skipped_file(name), "{name}");
    }
}

#[test]
fn qualified_calls_to_parent_module_keep_local_affinity() {
    let files = [
        ("src/lib.rs", "pub mod auth; pub mod billing;"),
        (
            "src/auth/mod.rs",
            "pub mod session; pub mod verify; pub fn sign() -> u64 { 1 }",
        ),
        ("src/auth/session.rs", "pub fn open() -> u64 { super::sign() }"),
        ("src/auth/verify.rs", "pub fn check() -> u64 { crate::auth::sign() }"),
        ("src/billing/mod.rs", "pub mod checkout;"),
        (
            "src/billing/checkout.rs",
            "use crate::auth::session::open; use crate::auth::verify::check; pub fn run() -> u64 { open() + check() }",
        ),
    ];
    let (repo, paths) = fixture("gravity-rust-parent", &files);
    assert!(check_module_gravity_at(&paths, repo.root()).is_empty());
}
