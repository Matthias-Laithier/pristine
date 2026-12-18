use super::{Case, assert_cases, assert_check, rust};
use crate::checks::core::readability_basic::{dispatch_chains, greppable_names};
use crate::syntax::Language;
const PYTHON_CHAIN: &str = "def route(event):\n    if event.type == 'paid':\n        settle(event)\n    elif event.type is Kind.FAILED:\n        retry(event)\n    elif event.type == 3 or event.type == -4:\n        reopen(event)\n";
const PY: Language = Language::Python;
const JS: Language = Language::JavaScript;
const TS: Language = Language::TypeScript;
const RUST: Language = Language::Rust;
const PYTHON_TWO_BRANCHES: &str = "def route(event):\n    if event.type == 'paid':\n        settle(event)\n    elif event.type == 'failed':\n        retry(event)\n";
const PYTHON_GUARDS: &str = "def route(event):\n    if event.type == 'paid':\n        return settle(event)\n    if event.type == 'failed':\n        return retry(event)\n    if event.type == 'refunded':\n        return reopen(event)\n";
const PYTHON_MATCH: &str = "def route(event):\n    match event.type:\n        case 'paid':\n            settle(event)\n        case Kind.FAILED | Kind.LOST:\n            retry(event)\n        case 3:\n            reopen(event)\n";
const RUST_CHAIN: &str = "fn route(kind: &str) {\n    if kind == \"a\" {\n        settle();\n    } else if kind == \"b\" {\n        retry();\n    } else if kind == \"c\" {\n        reopen();\n    }\n}\n";
const RUST_MATCH: &str = "fn route(kind: &str) {\n    match kind {\n        \"a\" => settle(),\n        \"b\" => retry(),\n        \"c\" => reopen(),\n        _ => return,\n    }\n}\n";
const CHAIN_CASES: &[Case] = &[
    ("route.py", PY, PYTHON_CHAIN, &[(2, "error")]),
    ("route.py", PY, PYTHON_TWO_BRANCHES, &[]),
    ("route.py", PY, PYTHON_GUARDS, &[]),
    (
        "route.js",
        JS,
        "if (k === 'a') f(); else if (k == Kind.B) g(); else if ((k === 1 || k === 2)) h();",
        &[(1, "error")],
    ),
    (
        "route.js",
        JS,
        "if (k === 'a') f(); else if (j === 'b') g(); else if (k === `c${x}`) h();",
        &[],
    ),
    (
        "route.ts",
        TS,
        "if (typeof k === 'string') f(); else if (typeof k === 'number') g(); else if (typeof k === 'object') h();",
        &[],
    ),
    ("route.py", PY, PYTHON_MATCH, &[]),
    (
        "route.js",
        JS,
        "switch (k) { case 'a': a(); break; case Kind.B: case 3: b(); break; case 4: c(); }",
        &[(1, "warning")],
    ),
    (
        "route.js",
        JS,
        "switch (k) { case 'a': case 'b': case 'c': return true; default: return false; }",
        &[],
    ),
    ("route.rs", RUST, RUST_CHAIN, &[(2, "error")]),
    (
        "route.rs",
        RUST,
        "fn route(kind: &str) {\n    if kind == \"a\" {\n        settle();\n    } else if kind == \"b\" {\n        retry();\n    }\n}\n",
        &[],
    ),
    (
        "route.rs",
        RUST,
        "fn route(kind: &str) {\n    if kind == \"a\" { return; }\n    if kind == \"b\" { return; }\n    if kind == \"c\" { return; }\n}\n",
        &[],
    ),
    (
        "route.rs",
        RUST,
        "fn route(kind: Kind) {\n    if kind == Kind::A {\n        settle();\n    } else if kind == Kind::B {\n        retry();\n    } else if kind == Kind::C || kind == Kind::D {\n        reopen();\n    }\n}\n",
        &[(2, "error")],
    ),
    (
        "route.rs",
        RUST,
        "fn route(kind: &str, other: &str) {\n    if kind == \"a\" {\n        settle();\n    } else if other == \"b\" {\n        retry();\n    } else if kind == \"c\" {\n        reopen();\n    }\n}\n",
        &[],
    ),
];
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
fn flags_if_else_if_chains_and_switches() {
    assert_cases(&dispatch_chains::CHECK, CHAIN_CASES);
    let findings = (dispatch_chains::CHECK.run)(&rust(RUST_CHAIN));
    let message = &findings[0].message;
    assert!(message.contains("match expression"), "{message}");
}
#[test]
fn rust_match_is_idiomatic_value_dispatch() {
    assert_check(&rust(RUST_MATCH), &dispatch_chains::CHECK, &[]);
}
#[test]
fn flags_unsearchable_names_and_allows_searchable_ones() {
    assert_cases(&greppable_names::CHECK, NAME_CASES);
}
