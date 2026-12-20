use super::CHECK;
use crate::checks::core::test_support::{finding_lines, run_check_at, run_python_check};
use crate::reports::findings::Severity;
use crate::syntax::Language;

const RUST: Language = Language::Rust;
const FUTURE_ONLY: &str = "from __future__ import annotations\n";
const FUTURE_MODELS: &str = "from __future__ import annotations\nimport pkg.models\n";
const PY_BARREL: &str =
    "\"\"\"Exports.\"\"\"\n# comment\nfrom __future__ import annotations\nimport os\nfrom .models import Model\n";
const TWO_DOCSTRINGS: &str = "\"\"\"Exports.\"\"\"\n\"\"\"Second.\"\"\"\nfrom pkg import Foo\n";
const TRAILING_DOCSTRINGS: &str = "\"\"\"Exports.\"\"\"\nfrom pkg import Foo\n\"\"\"Second.\"\"\"\n";
const LAZY_BARREL: &str = "lazy import os\nlazy from pkg import Foo as Foo, Bar as Bar\nfrom . import Baz\npass\n";
const RUST_BARREL: &str = concat!(
    "// module comment\n",
    "use std::fmt;\n",
    "pub use crate::orders::model::Order;\n",
    "pub use super::service::submit;\n",
);

#[test]
fn barrel_module_rules_and_exemptions() {
    for &(path, source, expected) in &[
        ("api.py", PY_BARREL, &[5usize][..]),
        ("api.py", LAZY_BARREL, &[2]),
        ("api.py", TWO_DOCSTRINGS, &[]),
        ("api.py", TRAILING_DOCSTRINGS, &[]),
        ("api.py", FUTURE_ONLY, &[]),
        ("future.py", FUTURE_MODELS, &[]),
        ("pkg/__init__.py", "from pkg import Foo\n", &[]),
        ("api.py", "from pkg import Foo\nVALUE = 1\n", &[]),
        ("db/MigrationHelpers/api.py", "from pkg import Foo\n", &[]),
    ] {
        assert_eq!(
            finding_lines(&run_python_check(&CHECK, path, source)),
            expected,
            "{path}"
        );
    }
}

#[test]
fn str29_flags_rust_reexport_barrels_and_exempts_facade_paths() {
    let findings = run_check_at(&CHECK, "src/orders/reexports.rs", RUST_BARREL, RUST, false);
    assert_eq!(finding_lines(&findings), vec![3]);
    assert_eq!(findings[0].severity, Severity::Error);
    for path in [
        "src/lib.rs",
        "src/orders/mod.rs",
        "src/main.rs",
        "src/prelude.rs",
        "src/prelude/v1.rs",
        "build.rs",
        "migrations/reexports.rs",
    ] {
        assert!(
            run_check_at(&CHECK, path, RUST_BARREL, RUST, false).is_empty(),
            "{path}"
        );
    }
    assert!(run_check_at(&CHECK, "tests/reexports.rs", RUST_BARREL, RUST, true).is_empty());
}

#[test]
fn str29_protects_external_restricted_cfg_and_doc_hidden_facades() {
    let sources = [
        "mod model;\npub use model::Order;\n",
        "pub(crate) use crate::orders::Order;\n",
        "pub use serde::Serialize;\n",
        "pub use crate::orders::Order;\npub use workspace_macros::derive_it;\n",
        "#![cfg(unix)]\npub use crate::orders::Order;\n",
        "#[cfg(unix)]\npub use self::unix::Platform;\n",
        "#![doc(hidden)]\npub use crate::orders::Order;\n",
        "#[doc(hidden)]\npub use crate::orders::Order;\n",
        "pub use crate::orders::Order;\npub fn count() -> usize { 1 }\n",
        "use crate::orders::Order;\n",
        "#![cfg(test)]\npub use crate::orders::Order;\n",
    ];
    for source in sources {
        assert!(
            run_check_at(&CHECK, "src/orders/exports.rs", source, RUST, false).is_empty(),
            "{source}"
        );
    }
}
