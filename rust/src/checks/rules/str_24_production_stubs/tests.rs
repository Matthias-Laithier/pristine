use super::CHECK;
use crate::checks::core::test_support::{finding_lines, run_check_at, run_python_check};
use crate::reports::findings::Severity;
use crate::syntax::Language;

const TS: Language = Language::TypeScript;
const RUST: Language = Language::Rust;
const STUBS: &str = concat!(
    "from abc import ABC, abstractmethod\nfrom typing import Protocol\n\nclass Base(ABC):\n    @abstractmethod\n    def ok_abs(self) -> int:\n        raise NotImplementedError\n\nclass Proto(Protocol):\n    def ok_proto(self) -> int:\n        ...\n\n",
    "def bad_not_impl() -> int:\n    raise NotImplementedError('later')\n\ndef bad_pass() -> None:\n    pass\n\ndef bad_todo() -> str:\n    return 'TODO: wire up'\n"
);
const SCRIPT_STUBS: &str = concat!(
    "export function badThrow(): number { throw new Error(\"Not implemented yet\"); }\nexport function badReturn(): string { return \"TBD\"; }\n",
    "export function okPlatform(ok: boolean): number {\n  if (!ok) { throw new Error(\"CLI registration is not implemented on this platform.\"); }\n  return 1;\n}\n"
);
const EXEMPT_STUBS: &str = "class Early:\n    def __enter__(self):\n        pass\n    def noop(self) -> None:\n        pass\n    def bad(self) -> int:\n        pass\n\n@overload\ndef overloaded() -> int:\n    ...\n\ndef bad_ellipsis() -> int:\n    ...\n";
const RUST_STUBS: &str = "fn load() {\n    todo!()\n}\n\nfn save() {\n    std::unimplemented!(\"later\");\n}\n";

#[test]
fn flags_python_stubs_and_placeholder_returns() {
    let findings = run_python_check(&CHECK, "src/app.py", STUBS);
    assert_eq!(finding_lines(&findings), vec![14, 17, 20]);
    assert_eq!(findings[0].severity, Severity::Error);
    assert_eq!(findings[1].severity, Severity::Warning);
    assert!(run_python_check(&CHECK, "src/store-fixture.py", "def f():\n    pass\n").is_empty());
}

#[test]
fn flags_script_throws_and_returns() {
    assert_eq!(
        finding_lines(&run_check_at(&CHECK, "src/app.ts", SCRIPT_STUBS, TS, false)),
        vec![1, 2]
    );
}

#[test]
fn honors_noop_none_dunders_overloads_and_declaration_files() {
    assert_eq!(
        finding_lines(&run_python_check(&CHECK, "src/app.py", EXEMPT_STUBS)),
        vec![7, 14]
    );
    assert!(run_python_check(&CHECK, "src/api.pyi", "def bad():\n    pass\n").is_empty());
    assert!(
        run_check_at(
            &CHECK,
            "src/api.d.ts",
            "export function bad(): number { throw new Error(\"TODO\"); }\n",
            TS,
            false,
        )
        .is_empty()
    );
}

#[test]
fn flags_rust_stub_macros_as_errors() {
    let findings = run_check_at(&CHECK, "src/store.rs", RUST_STUBS, RUST, false);
    assert_eq!(finding_lines(&findings), vec![2, 6]);
    assert!(findings.iter().all(|finding| finding.severity == Severity::Error));
    assert!(findings[1].message.contains("'unimplemented!()'"));
}

#[test]
fn exempts_rust_test_scopes_and_ordinary_macros() {
    for source in [
        "#[cfg(test)]\nmod tests {\n    #[test]\n    fn pending() {\n        todo!()\n    }\n}\n",
        "#[test]\nfn pending() {\n    todo!()\n}\n",
        "#[cfg(not(test))]\nmod production {\n    fn load() {\n        todo!()\n    }\n}\n",
    ] {
        let expected = usize::from(source.contains("not(test)"));
        assert_eq!(
            run_check_at(&CHECK, "src/store.rs", source, RUST, false).len(),
            expected,
            "{source}"
        );
    }
    let ordinary = "fn build() {\n    println!(\"ready\");\n    vec![1, 2, 3];\n}\n";
    assert!(run_check_at(&CHECK, "src/store.rs", ordinary, RUST, false).is_empty());
    assert!(run_check_at(&CHECK, "tests/store.rs", "fn load() {\n    todo!()\n}\n", RUST, true).is_empty());
    assert_eq!(
        finding_lines(&run_python_check(
            &CHECK,
            "app.py",
            "def load():\n    raise NotImplementedError()\n"
        )),
        vec![2]
    );
    assert!(CHECK.summary.contains("Rust") && CHECK.summary.contains("todo!()"));
}
