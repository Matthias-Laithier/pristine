use super::parsing::{lines, run, run_at};
use crate::reports::findings::Severity;
use crate::syntax::Language;

const PY: Language = Language::Python;
const TS: Language = Language::TypeScript;
const RUST: Language = Language::Rust;
type Case = (
    Language,
    &'static str,
    &'static str,
    &'static str,
    bool,
    &'static [usize],
);

const INIT: &str = "\"\"\"Package facade.\"\"\"\nfrom pkg.core import run\nDEFAULT_LIMIT = 10\n";
const MATCH: &str = "def one(value):\n    match value:\n        case 1:\n            pass\n\nmatch = 1\n";
const ALIASES: &str = "import os as os\nfrom pkg import Foo as Foo, Bar as Baz\n";
const MULTILINE: &str =
    "import os as os\nfrom pkg import Foo as Foo\nfrom . import Bar as Bar\nimport sys as sys, pathlib as pathlib\n";
const LAZY: &str =
    "from __future__ import annotations as annotations\nlazy import os as os\nlazy from pkg import Foo as Foo\n";
const WRAPPED: &str = "from pkg import (\n    Foo as Foo,\n    Bar as Baz,\n    Baz as Baz,\n)\nimport os as\tos\n";
const MEANINGFUL: &str =
    "import pkg.mod as mod\nfrom pkg import Foo as Bar\ntry:\n    run()\nexcept Err as Err:\n    raise\n";
const FUTURE_ONLY: &str = "from __future__ import annotations\n";
const FUTURE_MODELS: &str = "from __future__ import annotations\nimport pkg.models\n";
const BARREL: &str = concat!(
    "\"\"\"Exports.\"\"\"\n",
    "# comment\n",
    "from __future__ import annotations\n",
    "import os\n",
    "from .models import Model\n",
);
const TWO_DOCSTRINGS: &str = "\"\"\"Exports.\"\"\"\n\"\"\"Second.\"\"\"\nfrom pkg import Foo\n";
const TRAILING_DOCSTRINGS: &str = "\"\"\"Exports.\"\"\"\nfrom pkg import Foo\n\"\"\"Second.\"\"\"\n";
const LAZY_BARREL: &str = "lazy import os\nlazy from pkg import Foo as Foo, Bar as Bar\nfrom . import Baz\npass\n";
const NOQA: &str = concat!(
    "# fmt: off\n",
    "# fmt: on\n",
    "a = 1  # fmt: skip\n",
    "# ruff: noqa: F401, E501\n",
    "b = 2  # noqa: E501\n",
    "# noqa\n",
    "# ruff: noqa\n",
    "c = \"# fmt: off\"  # noqa: F401\n",
    "# flake8: noqa: e501\n",
);
const RUST_BYPASSES: &str = concat!(
    "#![allow(warnings)]\n",
    "\n",
    "#[rustfmt::skip]\n",
    "fn wide() {}\n",
    "\n",
    "#[allow(clippy::all)]\n",
    "fn strict() {}\n",
    "\n",
    "#[allow(clippy::pedantic, dead_code)]\n",
    "fn tidy() {}\n",
);
const RUST_TARGETED: &str = concat!(
    "#[allow(dead_code)]\n",
    "#[allow(clippy::module_inception)]\n",
    "#[allow(clippy::all_important)]\n",
    "#[cfg(test)]\n",
    "#[derive(Debug)]\n",
    "mod inner {}\n",
);
const SCRIPT_BYPASS: &str = "// fmt: off\n// eslint-disable-next-line no-console\nconst a = 1;\n";

fn assert_lines(cases: &[Case]) {
    for &(language, path, check, source, is_test, expected) in cases {
        let actual = lines(&run_at(path, source, language, is_test, check));
        assert_eq!(actual, expected, "{check} on {path}");
    }
}

#[test]
fn empty_init_rules() {
    assert_lines(&[
        (PY, "pkg/__init__.py", "STR-20", INIT, false, &[1, 2, 3]),
        (PY, "pkg/__init__.py", "STR-20", "# marker\n", false, &[]),
        (PY, "migrations/__init__.py", "STR-20", INIT, false, &[]),
        (PY, "pkg/module.py", "STR-20", INIT, false, &[]),
    ]);
}

#[test]
fn banned_match_rules() {
    assert_lines(&[
        (PY, "flow.py", "STR-26", MATCH, false, &[2]),
        (TS, "flow.ts", "STR-26", "const match = value.match(/a/);\n", false, &[]),
    ]);
}

#[test]
fn barrel_module_rules() {
    assert_lines(&[
        (PY, "api.py", "STR-29", BARREL, false, &[5]),
        (PY, "api.py", "STR-29", LAZY_BARREL, false, &[2]),
        (PY, "api.py", "STR-29", TWO_DOCSTRINGS, false, &[]),
        (PY, "api.py", "STR-29", TRAILING_DOCSTRINGS, false, &[]),
    ]);
}

#[test]
fn barrel_exemptions() {
    assert_lines(&[
        (PY, "api.py", "STR-29", FUTURE_ONLY, false, &[]),
        (PY, "future.py", "STR-29", FUTURE_MODELS, false, &[]),
        (PY, "pkg/__init__.py", "STR-29", "from pkg import Foo\n", false, &[]),
        (PY, "api.py", "STR-29", "from pkg import Foo\nVALUE = 1\n", false, &[]),
        (
            PY,
            "db/MigrationHelpers/api.py",
            "STR-29",
            "from pkg import Foo\n",
            false,
            &[],
        ),
    ]);
}

#[test]
fn import_alias_rules() {
    assert_lines(&[
        (PY, "exports.py", "STR-28", ALIASES, false, &[1, 2]),
        (PY, "exports.py", "STR-28", MULTILINE, false, &[1, 2, 3, 4, 4]),
        (PY, "exports.py", "STR-28", LAZY, false, &[1, 2, 3]),
        (PY, "exports.py", "STR-28", WRAPPED, false, &[2, 4, 6]),
        (PY, "aliases.py", "STR-28", MEANINGFUL, false, &[]),
    ]);
}

#[test]
fn import_alias_exemptions() {
    assert_lines(&[
        (PY, "pkg/api.pyi", "STR-28", ALIASES, false, &[]),
        (PY, "tests/test_pkg.py", "STR-28", ALIASES, true, &[]),
    ]);
}

#[test]
fn python_and_rust_bypass_rules() {
    assert_lines(&[
        (PY, "data.py", "STR-30", NOQA, false, &[1, 3, 4, 5, 6, 7, 9]),
        (RUST, "src/check.rs", "STR-30", RUST_BYPASSES, false, &[1, 3, 6, 9]),
        (RUST, "src/check.rs", "STR-30", RUST_TARGETED, false, &[]),
        (
            PY,
            "data.py",
            "STR-30",
            "# fmt: off\n# noqa\n# noqa: E501\n",
            false,
            &[1, 2, 3],
        ),
        (TS, "web/check.ts", "STR-30", SCRIPT_BYPASS, false, &[]),
        (Language::Tsx, "web/check.tsx", "STR-30", SCRIPT_BYPASS, false, &[]),
        (
            Language::JavaScript,
            "web/check.js",
            "STR-30",
            SCRIPT_BYPASS,
            false,
            &[],
        ),
    ]);
}

#[test]
fn rust_bypasses_are_errors() {
    let findings = run_at("src/check.rs", RUST_BYPASSES, RUST, false, "STR-30");
    assert_eq!(lines(&findings), vec![1, 3, 6, 9]);
    assert!(findings.iter().all(|finding| finding.severity == Severity::Error));
    assert!(run("data.py", "# fmt: on\n", "STR-30").is_empty());
}
