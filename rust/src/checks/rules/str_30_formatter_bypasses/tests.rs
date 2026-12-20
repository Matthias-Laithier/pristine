use super::CHECK;
use crate::checks::core::test_support::{finding_lines, run_check_at, run_python_check};
use crate::reports::findings::Severity;
use crate::syntax::Language;

const PY: Language = Language::Python;
const TS: Language = Language::TypeScript;
const RUST: Language = Language::Rust;
const NOQA: &str = "# fmt: off\n# fmt: on\na = 1  # fmt: skip\n# ruff: noqa: F401, E501\nb = 2  # noqa: E501\n# noqa\n# ruff: noqa\nc = \"# fmt: off\"  # noqa: F401\n# flake8: noqa: e501\n";
const RUST_BYPASSES: &str = "#![allow(warnings)]\n\n#[rustfmt::skip]\nfn wide() {}\n\n#[allow(clippy::all)]\nfn strict() {}\n\n#[allow(clippy::pedantic, dead_code)]\nfn tidy() {}\n";
const RUST_TARGETED: &str = "#[allow(dead_code)]\n#[allow(clippy::module_inception)]\n#[allow(clippy::all_important)]\n#[cfg(test)]\n#[derive(Debug)]\nmod inner {}\n";
const SCRIPT_BYPASS: &str = "// fmt: off\n// eslint-disable-next-line no-console\nconst a = 1;\n";

#[test]
fn python_and_rust_bypass_rules() {
    for &(language, path, source, expected) in &[
        (PY, "data.py", NOQA, &[1usize, 3, 4, 5, 6, 7, 9][..]),
        (RUST, "src/check.rs", RUST_BYPASSES, &[1, 3, 6, 9]),
        (RUST, "src/check.rs", RUST_TARGETED, &[]),
        (PY, "data.py", "# fmt: off\n# noqa\n# noqa: E501\n", &[1, 2, 3]),
        (TS, "web/check.ts", SCRIPT_BYPASS, &[]),
        (Language::Tsx, "web/check.tsx", SCRIPT_BYPASS, &[]),
        (Language::JavaScript, "web/check.js", SCRIPT_BYPASS, &[]),
    ] {
        assert_eq!(
            finding_lines(&run_check_at(&CHECK, path, source, language, false)),
            expected,
            "{path}"
        );
    }
    let findings = run_check_at(&CHECK, "src/check.rs", RUST_BYPASSES, RUST, false);
    assert_eq!(finding_lines(&findings), vec![1, 3, 6, 9]);
    assert!(findings.iter().all(|finding| finding.severity == Severity::Error));
    assert!(run_python_check(&CHECK, "data.py", "# fmt: on\n").is_empty());
}

#[test]
fn str30_flags_broad_conditional_rust_suppressions_and_allows_targeted_ones() {
    let bad = concat!(
        "#[cfg_attr(not(test), allow(warnings))]\nfn a() {}\n",
        "#![cfg_attr(feature = \"legacy\", allow(clippy::all))]\n",
        "#[cfg_attr(all(unix, feature = \"x\"), allow(clippy::pedantic, dead_code))]\nfn b() {}\n",
        "#[cfg_attr(any(unix, windows), rustfmt::skip)]\nfn c() {}\n",
        "#[cfg_attr(unix, cfg_attr(feature = \"x\", allow(warnings)))]\nfn d() {}\n",
        "#[allow(clippy::nursery, reason = \"legacy, keep\")]\nfn e() {}\n",
        "#[expect(warnings)]\nfn f() {}\n",
    );
    let findings = run_check_at(&CHECK, "src/check.rs", bad, RUST, false);
    assert_eq!(finding_lines(&findings), vec![1, 3, 4, 6, 8, 10, 12]);
    assert!(findings.iter().all(|item| item.severity == Severity::Error));

    let good = concat!(
        "#[cfg_attr(test, allow(dead_code))]\n",
        "#[cfg_attr(test, allow(clippy::float_cmp))]\n",
        "#[cfg_attr(feature = \"serde\", derive(Serialize))]\n",
        "#[cfg_attr(not(feature = \"std\"), allow(unused_imports))]\n",
        "#[allow(clippy::struct_field_names, reason = \"api, schema\")]\n",
        "struct Api { api_id: u32 }\n",
    );
    assert!(run_check_at(&CHECK, "src/check.rs", good, RUST, false).is_empty());
}
