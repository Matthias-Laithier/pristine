use crate::checks::definitions::CheckLanguages;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::{Language, ParsedFile};

use super::FILE_CHECKS;

fn run_at(path: &str, source: &str, language: Language, is_test: bool, check_id: &str) -> Vec<Finding> {
    let parsed = ParsedFile::parse(path.to_string(), language, source.to_string(), is_test).unwrap();
    let check = FILE_CHECKS.iter().find(|check| check.check_id == check_id).unwrap();
    (check.run)(&parsed)
}

fn run(path: &str, source: &str, check_id: &str) -> Vec<Finding> {
    run_at(path, source, Language::Python, false, check_id)
}

fn lines(findings: &[Finding]) -> Vec<usize> {
    findings.iter().map(|finding| finding.line).collect()
}

#[test]
fn str20_flags_init_statements_and_exempts_migrations() {
    let source = "\"\"\"Package facade.\"\"\"\nfrom pkg.core import run\nDEFAULT_LIMIT = 10\n";
    assert_eq!(lines(&run("pkg/__init__.py", source, "STR-20")), vec![1, 2, 3]);
    assert!(run("pkg/__init__.py", "# marker\n", "STR-20").is_empty());
    assert!(run("migrations/__init__.py", source, "STR-20").is_empty());
    assert!(run("pkg/module.py", source, "STR-20").is_empty());
}

#[test]
fn str24_flags_python_stubs_and_placeholder_returns() {
    let source = concat!(
        "from abc import ABC, abstractmethod\n",
        "from typing import Protocol\n\n",
        "class Base(ABC):\n",
        "    @abstractmethod\n",
        "    def ok_abs(self) -> int:\n",
        "        raise NotImplementedError\n\n",
        "class Proto(Protocol):\n",
        "    def ok_proto(self) -> int:\n",
        "        ...\n\n",
        "def bad_not_impl() -> int:\n",
        "    raise NotImplementedError('later')\n\n",
        "def bad_pass() -> None:\n",
        "    pass\n\n",
        "def bad_todo() -> str:\n",
        "    return 'TODO: wire up'\n",
    );
    let findings = run("src/app.py", source, "STR-24");
    assert_eq!(lines(&findings), vec![14, 17, 20]);
    assert_eq!(findings[0].severity, Severity::Error);
    assert_eq!(findings[1].severity, Severity::Warning);
    assert!(run("src/store-fixture.py", "def f():\n    pass\n", "STR-24").is_empty());
}

#[test]
fn str24_flags_script_throws_and_returns() {
    let source = concat!(
        "export function badThrow(): number { throw new Error(\"Not implemented yet\"); }\n",
        "export function badReturn(): string { return \"TBD\"; }\n",
        "export function okPlatform(ok: boolean): number {\n",
        "  if (!ok) { throw new Error(\"CLI registration is not implemented on this platform.\"); }\n",
        "  return 1;\n",
        "}\n",
    );
    assert_eq!(
        lines(&run_at("src/app.ts", source, Language::TypeScript, false, "STR-24")),
        vec![1, 2]
    );
}

#[test]
fn str25_flags_density_packed_statements_ternaries_and_parameters() {
    let source = concat!(
        "def packed(a: int, b: int, c: int) -> int:\n",
        "    x = a + 1; y = b + 2\n",
        "    return ((1 if c > 0 else 2) if a > 0 else 3) if x > 0 else 4\n\n",
        "def _soup(a: int, b: int, c: int, d: int, e: int, f: int, g: int, h: int, i: int, j: int) -> int:\n",
        "    return a + b + c + d + e + f + g + h + i + j\n",
    );
    assert_eq!(lines(&run("src/golf.py", source, "STR-25")), vec![2, 3, 5]);
    let long = format!("a = \"{}\"\n", "é".repeat(295));
    assert_eq!(lines(&run("data.py", &long, "STR-25")), vec![1]);
}

#[test]
fn str25_flags_script_compression_and_iifes() {
    let source = concat!(
        "export function run(a: boolean, b: boolean, c: boolean, d: boolean): number {\n",
        "  const x = 1; const y = 2;\n",
        "  const ok = a ? (b ? 1 : 2) : 3;\n",
        "  const z = a ? (b ? (c ? 1 : 2) : 3) : 4;\n",
        "  const w = (() => { return x + y + z + ok; })();\n",
        "  return d ? w : 0;\n",
        "}\n",
    );
    assert_eq!(
        lines(&run_at("src/golf.ts", source, Language::TypeScript, false, "STR-25")),
        vec![2, 4, 5]
    );
}

#[test]
fn str26_flags_only_match_statements() {
    let source = "def one(value):\n    match value:\n        case 1:\n            pass\n\nmatch = 1\n";
    assert_eq!(lines(&run("flow.py", source, "STR-26")), vec![2]);
    assert!(
        run_at(
            "flow.ts",
            "const match = value.match(/a/);\n",
            Language::TypeScript,
            false,
            "STR-26"
        )
        .is_empty()
    );
}

#[test]
fn str27_flags_assignments_mutations_deletions_and_imports() {
    let source = concat!(
        "__all__ = ['one']\n",
        "__all__ += ['two']\n",
        "globals()[\"__all__\"] = []\n",
        "__all__.append('three')\n",
        "setattr(mod, \"__all__\", [])\n",
        "from .sub import exports as __all__\n",
        "del __all__\n",
    );
    assert_eq!(lines(&run("exports.py", source, "STR-27")), vec![1, 2, 3, 4, 5, 6, 7]);
    assert!(run("exports.py", "EXPORT_LIST = \"__all__\"\n", "STR-27").is_empty());
}

#[test]
fn str28_flags_only_redundant_aliases_outside_tests_and_stubs() {
    let source = "import os as os\nfrom pkg import Foo as Foo, Bar as Baz\n";
    assert_eq!(lines(&run("exports.py", source, "STR-28")), vec![1, 2]);
    assert!(run("pkg/api.pyi", source, "STR-28").is_empty());
    assert!(run_at("tests/test_pkg.py", source, Language::Python, true, "STR-28").is_empty());
}

#[test]
fn str29_flags_import_only_barrels_at_first_regular_from_import() {
    let source = concat!(
        "\"\"\"Exports.\"\"\"\n",
        "# comment\n",
        "from __future__ import annotations\n",
        "import os\n",
        "from .models import Model\n",
    );
    assert_eq!(lines(&run("api.py", source, "STR-29")), vec![5]);
    assert!(run("api.py", "from __future__ import annotations\n", "STR-29").is_empty());
    assert!(run("pkg/__init__.py", "from pkg import Foo\n", "STR-29").is_empty());
    assert!(run("api.py", "from pkg import Foo\nVALUE = 1\n", "STR-29").is_empty());
    assert!(
        run(
            "api.py",
            "\"\"\"Exports.\"\"\"\n\"\"\"Second.\"\"\"\nfrom pkg import Foo\n",
            "STR-29"
        )
        .is_empty()
    );
    assert!(
        run(
            "api.py",
            "\"\"\"Exports.\"\"\"\nfrom pkg import Foo\n\"\"\"Second.\"\"\"\n",
            "STR-29"
        )
        .is_empty()
    );
}

#[test]
fn str30_flags_formatter_blanket_noqa_and_e501_only() {
    let source = concat!(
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
    assert_eq!(lines(&run("data.py", source, "STR-30")), vec![1, 3, 4, 5, 6, 7, 9]);
}

#[test]
fn str31_flags_static_json_and_packed_records_but_not_runtime_inputs() {
    let source = concat!(
        "from json import loads as decode\n",
        "import orjson\n",
        "DATA = '{\"width\": 2}'\n",
        "config = Config.model_validate_json(DATA)\n",
        "values = decode('[1, 2]')\n",
        "options = orjson.loads(b'{}')\n",
        "items = TypeAdapter(list[int]).validate_json('[1]')\n",
        "fonts = \"a:1|b:2|c:3|d:4|e:5\".strip().split(\"|\")\n",
        "other = decode(response.text)\n",
        "scalar = decode('42')\n",
    );
    assert_eq!(lines(&run("data.py", source, "STR-31")), vec![4, 5, 6, 7, 8]);
    assert!(run_at("tests/test_payload.py", source, Language::Python, true, "STR-31").is_empty());
}

#[test]
fn str31_follows_single_assignment_scopes_and_stops_at_rebinding() {
    let source = concat!(
        "import json\n",
        "raw = '{\"width\": 100}'\n",
        "alias = raw\n",
        "def config(raw):\n",
        "    data: str = alias\n",
        "    return json.loads(data)\n",
        "def local():\n",
        "    data = '{\"height\": 200}'\n",
        "    return Config.model_validate(json.loads(data))\n",
        "def other():\n",
        "    return Config.model_validate_json((' [1' + ',2] ').strip())\n",
        "def replace():\n",
        "    data = '[1]'\n",
        "    data = read()\n",
        "    return json.loads(data)\n",
    );
    assert_eq!(lines(&run("config.py", source, "STR-31")), vec![6, 9, 11]);
}

#[test]
fn str25_requires_indented_bodies_and_rejects_function_ellipses() {
    let source = concat!(
        "class Foo: pass\n",
        "def foo() -> str: ...\n",
        "if ready: run(); stop()\n",
        "else: wait()\n",
        "for item in items: process(item)\n",
        "while active: tick()\n",
        "try: execute()\n",
        "except ValueError: recover()\n",
        "def identity(\n",
        "    value: str,\n",
        ") -> str: return value\n",
        "class Empty:\n",
        "    pass\n",
        "def stub() -> str:\n",
        "    pass\n",
        "if ready:  # comment\n",
        "    a, b = pair if condition else fallback\n",
        "match value:\n",
        "    case 1: run()\n",
        "    case _:\n",
        "        stop()\n",
    );
    assert_eq!(
        lines(&run("src/example.py", source, "STR-25")),
        vec![1, 2, 3, 4, 5, 6, 7, 8, 11, 19]
    );
    let ellipses = concat!(
        "class Reader(Protocol):\n",
        "    def read(self) -> str: ...\n",
        "    async def fetch(self) -> str:\n",
        "        \"\"\"Fetch a document.\"\"\"\n",
        "        ...  # placeholder\n",
        "def stub():\n",
        "    (...)\n",
        "def select(array: tuple[str, ...]):\n",
        "    return array[..., 0]\n",
        "def value():\n",
        "    return ...\n",
        "def work():\n",
        "    ...\n",
        "    run()\n",
    );
    assert_eq!(lines(&run("src/example.py", ellipses, "STR-25")), vec![2, 5, 7]);
    assert!(run("src/api.pyi", "def read() -> str: ...\n", "STR-25").is_empty());
}

#[test]
fn str31_stops_at_runtime_bindings_and_comprehension_scopes() {
    let source = concat!(
        "import json\n",
        "RAW = '[1]'\n",
        "def parse(RAW: str):\n",
        "    return json.loads(RAW)\n",
        "def replace():\n",
        "    data = '[1]'\n",
        "    data = read()\n",
        "    return json.loads(data)\n",
        "def choose(flag):\n",
        "    if flag:\n",
        "        RAW = read()\n",
        "    return json.loads(RAW)\n",
        "def iterate(items):\n",
        "    return [json.loads(RAW) for RAW in items]\n",
        "def runtime():\n",
        "    return json.loads('[1]' + read())\n",
        "fonts = 'a:1|b:2|c:3|d:4'.split('|')\n",
    );
    assert!(run("config.py", source, "STR-31").is_empty());
}

#[test]
fn str24_honors_noop_none_dunders_overloads_and_declaration_files() {
    let source = concat!(
        "class Early:\n",
        "    def __enter__(self):\n",
        "        pass\n",
        "    def noop(self) -> None:\n",
        "        pass\n",
        "    def bad(self) -> int:\n",
        "        pass\n\n",
        "@overload\n",
        "def overloaded() -> int:\n",
        "    ...\n\n",
        "def bad_ellipsis() -> int:\n",
        "    ...\n",
    );
    assert_eq!(lines(&run("src/app.py", source, "STR-24")), vec![7, 14]);
    assert!(run("src/api.pyi", "def bad():\n    pass\n", "STR-24").is_empty());
    assert!(
        run_at(
            "src/api.d.ts",
            "export function bad(): number { throw new Error(\"TODO\"); }\n",
            Language::TypeScript,
            false,
            "STR-24"
        )
        .is_empty()
    );
}

#[test]
fn str25_density_thresholds_and_script_exemptions() {
    let source = format!(
        "a = \"{}\"\nb = \"{}\"\nc = [{}]\nd = (\n{}\n)\ne = [\n{}\n]\n",
        "é".repeat(294),
        "é".repeat(295),
        "0,".repeat(20),
        "1,".repeat(21),
        "2,\n".repeat(25),
    );
    assert_eq!(lines(&run("data.py", &source, "STR-25")), vec![2, 5]);
    assert!(
        run_at(
            "src/app.ts",
            "export function f() { const x = 1; const y = 2; }\n",
            Language::TypeScript,
            false,
            "STR-25"
        )
        .is_empty()
    );
    assert!(
        run_at(
            "src/app.ts",
            "export function f(): number {\n  const w = (async () => { return 1; })();\n  return w;\n}\n",
            Language::TypeScript,
            false,
            "STR-25"
        )
        .is_empty()
    );
    assert!(
        run_at(
            "src/app.ts",
            "const w = (() => { return 1; })();\n",
            Language::TypeScript,
            false,
            "STR-25"
        )
        .is_empty()
    );
}

#[test]
fn str27_covers_annotated_unpacked_walrus_and_dynamic_writes() {
    let assignments = concat!(
        "__all__ = [\"one\"]\n",
        "__all__: list[str] = [\"two\"]\n",
        "__all__: tuple[str, ...]\n",
        "other = __all__ = [\"three\"]\n",
        "__all__, extra = [\"four\"], 1\n",
        "if (__all__ := [\"five\"]):\n",
        "    pass\n",
    );
    assert_eq!(lines(&run("exports.py", assignments, "STR-27")), vec![1, 2, 3, 4, 5, 6]);
    let mutations = concat!(
        "__all__ += [\"a\"]\n",
        "__all__[0] = \"b\"\n",
        "__all__.append(\"c\")\n",
        "__all__.extend([\"d\"])\n",
        "__all__.insert(0, \"e\")\n",
        "__all__.sort()\n",
        "mod.__all__ = [\"f\"]\n",
        "mod.__all__ += [\"g\"]\n",
        "mod.__all__.append(\"h\")\n",
    );
    assert_eq!(
        lines(&run("mutate.py", mutations, "STR-27")),
        (1..=9).collect::<Vec<_>>()
    );
    let dynamic = concat!(
        "globals()[\"__all__\"] = [\"a\"]\n",
        "locals()[\"__all__\"] = [\"b\"]\n",
        "vars(mod)[\"__all__\"] = [\"c\"]\n",
        "mod.__dict__[\"__all__\"] = [\"d\"]\n",
        "globals().setdefault(\"__all__\", [\"e\"])\n",
        "setattr(mod, \"__all__\", [\"f\"])\n",
        "delattr(mod, \"__all__\")\n",
    );
    assert_eq!(
        lines(&run("dynamic.py", dynamic, "STR-27")),
        (1..=7).collect::<Vec<_>>()
    );
    let deletions = concat!(
        "from .sub import __all__\n",
        "from .sub import exports as __all__\n",
        "del __all__\n",
        "del __all__[0]\n",
        "del mod.__all__\n",
        "del globals()[\"__all__\"]\n",
    );
    assert_eq!(
        lines(&run("rebind.py", deletions, "STR-27")),
        (1..=6).collect::<Vec<_>>()
    );
}

#[test]
fn str28_handles_lazy_multiline_and_meaningful_aliases() {
    let source = concat!(
        "import os as os\n",
        "from pkg import Foo as Foo\n",
        "from . import Bar as Bar\n",
        "import sys as sys, pathlib as pathlib\n",
    );
    assert_eq!(lines(&run("exports.py", source, "STR-28")), vec![1, 2, 3, 4, 4]);
    let lazy = concat!(
        "from __future__ import annotations as annotations\n",
        "lazy import os as os\n",
        "lazy from pkg import Foo as Foo\n",
    );
    assert_eq!(lines(&run("exports.py", lazy, "STR-28")), vec![1, 2, 3]);
    let multiline = "from pkg import (\n    Foo as Foo,\n    Bar as Baz,\n    Baz as Baz,\n)\nimport os as\tos\n";
    assert_eq!(lines(&run("exports.py", multiline, "STR-28")), vec![2, 4, 6]);
    let meaningful = concat!(
        "import pkg.mod as mod\n",
        "from pkg import Foo as Bar\n",
        "try:\n",
        "    run()\n",
        "except Err as Err:\n",
        "    raise\n",
    );
    assert!(run("aliases.py", meaningful, "STR-28").is_empty());
}

#[test]
fn str29_handles_lazy_imports_future_only_modules_and_migration_paths() {
    let lazy = "lazy import os\nlazy from pkg import Foo as Foo, Bar as Bar\nfrom . import Baz\npass\n";
    assert_eq!(lines(&run("api.py", lazy, "STR-29")), vec![2]);
    assert!(
        run(
            "future.py",
            "from __future__ import annotations\nimport pkg.models\n",
            "STR-29"
        )
        .is_empty()
    );
    assert!(run("db/MigrationHelpers/api.py", "from pkg import Foo\n", "STR-29").is_empty());
}

#[test]
fn str31_honors_pipe_thresholds_separators_and_keyword_inputs() {
    let records = (0..10)
        .map(|index| format!("entry{index}:12345"))
        .collect::<Vec<_>>()
        .join("|");
    let long_pipe = format!("fonts = \"{records}\".split(\"|\")\n");
    assert_eq!(lines(&run("data.py", &long_pipe, "STR-31")), vec![1]);
    assert_eq!(
        lines(&run(
            "data.py",
            "records = \"a=1;b=2;c=3;d=4;e=5\".split(\";\")\n",
            "STR-31"
        )),
        vec![1]
    );
    assert!(run("data.py", "records = \"a=b|c=d|e=f|g=h\".split(\"|\")\n", "STR-31").is_empty());
    assert!(run("data.py", "records = \"a|b|c|d|e|f|g|h|i|j\".split(\"|\")\n", "STR-31").is_empty());
    let keywords = "import json\na = json.loads(s='[1]')\nb = json.loads(text='[1]')\n";
    assert_eq!(lines(&run("data.py", keywords, "STR-31")), vec![2]);
}

#[test]
fn metadata_matches_the_ported_checks() {
    let expected = [
        (
            "STR-20",
            "Empty __init__.py",
            "Python __init__.py files containing any statement. Tests and migration directories are exempt.",
            CheckLanguages::PythonOnly,
        ),
        (
            "STR-24",
            "Unimplemented Production Stubs and Placeholders",
            concat!(
                "Non-test production functions containing unimplemented stubs (Python raise NotImplementedError, bare pass/... ",
                "outside @abstractmethod/@overload/ABC/Protocol/Exception classes; JS/TS throw new Error('not implemented'/'TODO')) ",
                "or returning literal placeholder strings ('TODO', 'FIXME', 'TBD', 'placeholder', 'not implemented')."
            ),
            CheckLanguages::All,
        ),
        (
            "STR-25",
            "Code Golf and Artificial Compression",
            concat!(
                "Python lines over 300 characters or over 20 elements of one collection literal per line. ",
                "Multiple statements packed onto one line with ';', inline Python bodies, and sole ellipsis function bodies (allowed in .pyi), ",
                "deeply nested ternaries (depth >= 3 or nested in true/consequent branch), ",
                "Python private helpers taking 10+ parameters, and synchronous inline IIFEs inside JS/TS function bodies."
            ),
            CheckLanguages::All,
        ),
        (
            "STR-26",
            "Banned Python Match Statements",
            "Python match/case statements. Use if/elif/else instead (or a dict literal for 3+ constant values).",
            CheckLanguages::PythonOnly,
        ),
        (
            "STR-27",
            "Banned Python __all__",
            concat!(
                "Python __all__ definitions, mutations, deletions, and imports. ",
                "Import directly from the owning module and use a leading underscore for private names."
            ),
            CheckLanguages::PythonOnly,
        ),
        (
            "STR-28",
            "Redundant Python Import Aliases",
            concat!(
                "Redundant Python self-aliases (import x as x, from m import x as x) used as PEP 484 re-export markers. ",
                "Tests and .pyi stubs are exempt."
            ),
            CheckLanguages::PythonOnly,
        ),
        (
            "STR-29",
            "Python Re-Export Barrel Modules",
            concat!(
                "Named Python .py modules whose only executable statements are imports, including at least one from-import. ",
                "__init__.py (covered by STR-20), .pyi stubs, tests, and migration directories are exempt."
            ),
            CheckLanguages::PythonOnly,
        ),
        (
            "STR-30",
            "Python Formatter and Linter Bypasses",
            "Python fmt: off, fmt: skip, yapf: disable, blanket noqa and E501 suppressions, including Ruff and Flake8 directives.",
            CheckLanguages::PythonOnly,
        ),
        (
            "STR-31",
            "Encoded Python Data Structures",
            concat!(
                "Outside tests, static JSON objects/arrays passed to json, orjson, ujson or simplejson loads, model_validate_json ",
                "or validate_json. Follows single-assignment module and local names, aliases, literal + and strip(). ",
                "Also split on 10+ pipe-separated entries (100+ characters) or 5+ records with repeated fields ",
                "separated by pipes, semicolons, commas, tabs or newlines."
            ),
            CheckLanguages::PythonOnly,
        ),
    ];
    assert_eq!(FILE_CHECKS.len(), expected.len());
    for (check, (id, title, summary, languages)) in FILE_CHECKS.iter().zip(expected) {
        assert_eq!(check.check_id, id);
        assert_eq!(check.title, title);
        assert_eq!(check.summary, summary);
        assert_eq!(check.languages, languages);
    }
}
