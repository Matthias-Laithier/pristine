use super::CHECK;
use crate::checks::core::test_support::{finding_lines, run_check_at, run_python_check};
use crate::syntax::Language;

const MAX_ELEMENTS: usize = 20;
const PY: Language = Language::Python;
const TS: Language = Language::TypeScript;
const RUST: Language = Language::Rust;
const PACKED: &str = concat!(
    "def packed(a: int, b: int, c: int) -> int:\n    x = a + 1; y = b + 2\n    return ((1 if c > 0 else 2) if a > 0 else 3) if x > 0 else 4\n\n",
    "def _soup(a: int, b: int, c: int, d: int, e: int, f: int, g: int, h: int, i: int, j: int) -> int:\n    return a + b + c + d + e + f + g + h + i + j\n"
);
const SCRIPT_COMPRESSION: &str = concat!(
    "export function run(a: boolean, b: boolean, c: boolean, d: boolean): number {\n  const x = 1; const y = 2;\n  const ok = a ? (b ? 1 : 2) : 3;\n",
    "  const z = a ? (b ? (c ? 1 : 2) : 3) : 4;\n  const w = (() => { return x + y + z + ok; })();\n  return d ? w : 0;\n}\n"
);
const ELLIPSES: &str = concat!(
    "class Reader(Protocol):\n    def read(self) -> str: ...\n    async def fetch(self) -> str:\n        \"\"\"Fetch a document.\"\"\"\n        ...  # placeholder\ndef stub():\n    (...)\n",
    "def select(array: tuple[str, ...]):\n    return array[..., 0]\ndef value():\n    return ...\ndef work():\n    ...\n    run()\n"
);
const INDENTED_BODIES: &str = concat!(
    "class Foo: pass\ndef foo() -> str: ...\nif ready: run(); stop()\nelse: wait()\nfor item in items: process(item)\nwhile active: tick()\ntry: execute()\nexcept ValueError: recover()\ndef identity(\n    value: str,\n) -> str: return value\n",
    "class Empty:\n    pass\ndef stub() -> str:\n    pass\nif ready:  # comment\n    a, b = pair if condition else fallback\nmatch value:\n    case 1: run()\n    case _:\n        stop()\n"
);

fn check_lines(path: &str, source: &str, language: Language) -> Vec<usize> {
    finding_lines(&run_check_at(&CHECK, path, source, language, false))
}

#[test]
fn flags_python_density_packed_statements_ternaries_and_parameters() {
    assert_eq!(
        finding_lines(&run_python_check(&CHECK, "src/golf.py", PACKED)),
        vec![2, 3, 5]
    );
    let long = format!("a = \"{}\"\n", "é".repeat(295));
    assert_eq!(finding_lines(&run_python_check(&CHECK, "data.py", &long)), vec![1]);
}

#[test]
fn rejects_function_ellipsis_and_inline_bodies() {
    assert_eq!(
        finding_lines(&run_python_check(&CHECK, "src/example.py", ELLIPSES)),
        vec![2, 5, 7]
    );
    assert!(run_python_check(&CHECK, "src/api.pyi", "def read() -> str: ...\n").is_empty());
    assert_eq!(
        finding_lines(&run_python_check(&CHECK, "src/example.py", INDENTED_BODIES)),
        vec![1, 2, 3, 4, 5, 6, 7, 8, 11, 19]
    );
}

#[test]
fn keeps_density_thresholds() {
    let source = format!(
        "a = \"{}\"\nb = \"{}\"\nc = [{}]\nd = (\n{}\n)\ne = [\n{}\n]\n",
        "é".repeat(294),
        "é".repeat(295),
        "0,".repeat(20),
        "1,".repeat(21),
        "2,\n".repeat(25)
    );
    assert_eq!(check_lines("data.py", &source, PY), vec![2, 5]);
    let single_line = format!(
        "a = \"{}\"\nb = \"{}\"\nc = [{}]\nd = [{}]\n",
        "é".repeat(294),
        "é".repeat(295),
        "0,".repeat(20),
        "1,".repeat(21)
    );
    assert_eq!(check_lines("data.py", &single_line, PY), vec![2, 4]);
    assert!(run_check_at(&CHECK, "data.py", "def run():\n    return 1\n", PY, false).is_empty());
    assert_eq!(check_lines("packed.py", "def run():\n    a = 1; b = 2\n", PY), vec![2]);
    assert_eq!(check_lines("inline.py", "def run(): return 1\n", PY), vec![1]);
    assert!(run_check_at(&CHECK, "inline.py", "if ready:  # comment\n    run()\n", PY, false).is_empty());
}

#[test]
fn flags_script_compression_and_iifes() {
    assert_eq!(check_lines("src/golf.ts", SCRIPT_COMPRESSION, TS), vec![2, 4, 5]);
    for source in [
        "export function f() { const x = 1; const y = 2; }\n",
        "export function f(): number {\n  const w = (async () => { return 1; })();\n  return w;\n}\n",
        "const w = (() => { return 1; })();\n",
    ] {
        assert!(
            run_check_at(&CHECK, "src/app.ts", source, TS, false).is_empty(),
            "{source}"
        );
    }
}

#[test]
fn flags_rust_long_lines_outside_strings() {
    let long = format!("const MESSAGE: &str = \"{}\";\n", "x".repeat(300));
    assert_eq!(check_lines("src/app.rs", &long, RUST), vec![1]);
    let raw = format!("const SQL: &str = r#\"{}\"#;\n", "x".repeat(300));
    assert!(run_check_at(&CHECK, "src/app.rs", &raw, RUST, false).is_empty());
    let multiline = format!("const SQL: &str = \"{}\n{}\";\n", "x".repeat(300), "y".repeat(10));
    assert!(run_check_at(&CHECK, "src/app.rs", &multiline, RUST, false).is_empty());
}

#[test]
fn flags_rust_dense_arrays_and_vec_macros() {
    let dense_array = format!(
        "const VALUES: [u8; {}] = [{}];\n",
        MAX_ELEMENTS + 1,
        "1, ".repeat(MAX_ELEMENTS + 1)
    );
    assert_eq!(check_lines("src/app.rs", &dense_array, RUST), vec![1]);
    let dense_vec = format!("let values = vec![{}];\n", "1, ".repeat(MAX_ELEMENTS + 1));
    assert_eq!(check_lines("src/app.rs", &dense_vec, RUST), vec![1]);
    let allowed = format!("let values = vec![{}];\n", "1, ".repeat(MAX_ELEMENTS));
    assert!(run_check_at(&CHECK, "src/app.rs", &allowed, RUST, false).is_empty());
    assert!(CHECK.summary.contains("Rust") && CHECK.summary.contains("vec![]"));
}

#[test]
fn exempts_dense_literals_in_rust_test_scopes() {
    let dense = format!("[u8; {}] = [{}]", MAX_ELEMENTS + 1, "1, ".repeat(MAX_ELEMENTS + 1));
    let dense_expr = format!("[{}]", "1, ".repeat(MAX_ELEMENTS + 1));
    for source in [
        format!("#[cfg(test)]\nconst VALUES: {dense};\n"),
        format!("mod tests {{\n    #![cfg(test)]\n    const VALUES: {dense};\n}}\n"),
        format!("#[test]\n/// doc comment\nfn unit_test() {{ let values = {dense_expr}; }}\n"),
        format!("#[tokio::test]\nasync fn async_test() {{ let values = {dense_expr}; }}\n"),
    ] {
        assert!(
            run_check_at(&CHECK, "src/app.rs", &source, RUST, false).is_empty(),
            "{source}"
        );
    }
    let prod = format!("#[cfg(any(test, feature = \"test-utils\"))]\nconst VALUES: {dense};\n");
    assert_eq!(check_lines("src/app.rs", &prod, RUST), vec![2]);
}
