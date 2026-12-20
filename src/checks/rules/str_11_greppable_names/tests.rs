use super::CHECK;
use crate::checks::core::test_support::{Case, assert_cases};
use crate::syntax::Language;

const PY: Language = Language::Python;
const TS: Language = Language::TypeScript;
const RUST: Language = Language::Rust;
const NAME_CASES: &[Case] = &[
    (
        "jobs.py",
        PY,
        "handler = getattr(handlers, f\"on_{kind}\")\n",
        &[(1, "warning")],
    ),
    (
        "jobs.py",
        PY,
        "import importlib\nmodule = importlib.import_module(\"jobs.\" + kind)\n",
        &[(2, "warning")],
    ),
    ("jobs.py", PY, "from billing.handlers import *\n", &[(1, "error")]),
    (
        "jobs.ts",
        TS,
        "const steps = await import(`./steps/${kind}`);\n",
        &[(1, "warning")],
    ),
    (
        "jobs.ts",
        TS,
        "export { loadInvoice } from \"./invoices\";\n",
        &[(1, "warning")],
    ),
    ("jobs.py", PY, "handler = getattr(handlers, \"on_invoice\")\n", &[]),
    ("jobs.py", PY, "value = getattr(record, field_name)\n", &[]),
    (
        "jobs.ts",
        TS,
        "const messages = await import(`./messages/${locale}.json`);\n",
        &[],
    ),
    ("index.ts", TS, "export { loadInvoice } from \"./invoices\";\n", &[]),
    (
        "store.rs",
        RUST,
        "use billing::handlers::*;\nuse super::*;\n",
        &[(1, "error"), (2, "error")],
    ),
    (
        "store.rs",
        RUST,
        "use billing::{handlers::*, Invoice};\n",
        &[(1, "error")],
    ),
    ("store.rs", RUST, "use std::prelude::*;\n", &[]),
    ("store.rs", RUST, "use core::prelude::*;\n", &[]),
    ("store.rs", RUST, "use rayon::prelude::*;\n", &[]),
    ("store.rs", RUST, "use ::prelude::*;\n", &[]),
    ("store.rs", RUST, "use std::{io::Read, prelude::*};\n", &[]),
    (
        "store.rs",
        RUST,
        "#[cfg(test)]\nmod tests {\n    use super::*;\n}\n",
        &[],
    ),
    ("store.rs", RUST, "#[cfg(test)]\nuse super::*;\n", &[]),
    ("tests/store.rs", RUST, "use super::*;\n", &[]),
    (
        "store.rs",
        RUST,
        "#[cfg(not(test))]\nmod production {\n    use super::*;\n}\n",
        &[(3, "error")],
    ),
];

#[test]
fn flags_unsearchable_names_and_allows_searchable_ones() {
    assert_cases(&CHECK, NAME_CASES);
}
