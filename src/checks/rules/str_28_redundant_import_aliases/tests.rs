use super::CHECK;
use crate::checks::core::test_support::{finding_lines, run_check_at};
use crate::syntax::Language;

const PY: Language = Language::Python;
const RUST: Language = Language::Rust;
const ALIASES: &str = "import os as os\nfrom pkg import Foo as Foo, Bar as Baz\n";
const MULTILINE: &str =
    "import os as os\nfrom pkg import Foo as Foo\nfrom . import Bar as Bar\nimport sys as sys, pathlib as pathlib\n";
const LAZY: &str =
    "from __future__ import annotations as annotations\nlazy import os as os\nlazy from pkg import Foo as Foo\n";
const WRAPPED: &str = "from pkg import (\n    Foo as Foo,\n    Bar as Baz,\n    Baz as Baz,\n)\nimport os as\tos\n";
const MEANINGFUL: &str =
    "import pkg.mod as mod\nfrom pkg import Foo as Bar\ntry:\n    run()\nexcept Err as Err:\n    raise\n";

#[test]
fn import_alias_rules_and_exemptions() {
    for &(path, source, is_test, expected) in &[
        ("exports.py", ALIASES, false, &[1usize, 2][..]),
        ("exports.py", MULTILINE, false, &[1, 2, 3, 4, 4]),
        ("exports.py", LAZY, false, &[1, 2, 3]),
        ("exports.py", WRAPPED, false, &[2, 4, 6]),
        ("aliases.py", MEANINGFUL, false, &[]),
        ("pkg/api.pyi", ALIASES, false, &[]),
        ("tests/test_pkg.py", ALIASES, true, &[]),
    ] {
        assert_eq!(
            finding_lines(&run_check_at(&CHECK, path, source, PY, is_test)),
            expected,
            "{path}"
        );
    }
}

#[test]
fn str28_flags_redundant_rust_use_aliases_and_protects_idiomatic_aliases() {
    let bad = concat!(
        "use foo::Bar as Bar;\n",
        "use foo::{Bar as Bar, Baz as Qux};\n",
        "use a::b::{self as b, Item};\n",
        "pub use crate::x::Y as Y;\n",
        "use foo::r#type as r#type;\n",
    );
    let findings = run_check_at(&CHECK, "src/orders.rs", bad, RUST, false);
    assert_eq!(finding_lines(&findings), vec![1, 2, 3, 4, 5]);
    assert!(findings[0].message.contains("'Bar as Bar'"));
    assert!(findings[2].message.contains("'self as b'"));

    let good = concat!(
        "use std::fmt::Write as _;\n",
        "use foo::Bar as OtherBar;\n",
        "use a::b::{self as other_b, Item};\n",
        "#[cfg(test)]\nmod tests {\n    use foo::Bar as Bar;\n}\n",
    );
    assert!(run_check_at(&CHECK, "src/orders.rs", good, RUST, false).is_empty());
    assert!(run_check_at(&CHECK, "tests/orders.rs", bad, RUST, true).is_empty());
}
