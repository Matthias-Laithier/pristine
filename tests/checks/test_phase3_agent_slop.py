from pathlib import Path

import pytest

from pristine.checks.composition.architecture.dead_modules.check import check_dead_modules
from pristine.checks.composition.architecture.declared_deps.check import check_declared_deps
from pristine.checks.composition.architecture.singleton_resources.check import check_singleton_resources
from pristine.reports.findings import Severity
from tests.conftest import RunPristine, rule_findings


def test_str24_catches_python_production_stubs_and_exempts_abstracts(run_pristine: RunPristine) -> None:
    py_source = (
        "from abc import ABC, abstractmethod\nfrom typing import Protocol\n\n"
        "class Base(ABC):\n    @abstractmethod\n    def ok_abs(self) -> int:\n        raise NotImplementedError\n\n"
        "class Proto(Protocol):\n    def ok_proto(self) -> int:\n        ...\n\n"
        "def bad_not_impl() -> int:\n    raise NotImplementedError('later')\n\n"
        "def bad_pass() -> None:\n    pass\n\n"
        "def bad_todo() -> str:\n    return 'TODO: wire up'\n"
    )
    _, report = run_pristine({"src/app.py": py_source})
    assert rule_findings(report, "STR-24") == [(14, "error"), (17, "warning"), (20, "error")]


def test_str24_catches_script_production_stubs_and_exempts_conditional_errors(run_pristine: RunPristine) -> None:
    ts_source = (
        'export function badThrow(): number { throw new Error("Not implemented yet"); }\n'
        'export function badReturn(): string { return "TBD"; }\n'
        "export function okPlatform(ok: boolean): number {\n"
        '  if (!ok) { throw new Error("CLI registration is not implemented on this platform."); }\n'
        "  return 1;\n"
        "}\n"
    )
    _, report = run_pristine(
        {"src/app.ts": ts_source, "src/store-fixture.ts": 'export const f = () => { throw new Error("stub"); };\n'}
    )
    assert rule_findings(report, "STR-24") == [(1, "error"), (2, "error")]


def test_str25_catches_code_golf_semicolons_nested_ternaries_and_iifes(run_pristine: RunPristine) -> None:
    py_source = (
        "def packed(a: int, b: int, c: int) -> int:\n"
        "    x = a + 1; y = b + 2\n"
        "    return ((1 if c > 0 else 2) if a > 0 else 3) if x > 0 else 4\n\n"
        "def _soup(a: int, b: int, c: int, d: int, e: int, f: int, g: int, h: int, i: int, j: int) -> int:\n"
        "    return a + b + c + d + e + f + g + h + i + j\n"
    )
    ts_source = (
        "export function run(a: boolean, b: boolean, c: boolean, d: boolean): number {\n"
        "  const x = 1; const y = 2;\n"
        "  const ok = a ? (b ? 1 : 2) : 3;\n"
        "  const z = a ? (b ? (c ? 1 : 2) : 3) : 4;\n"
        "  const w = (() => { return x + y + z + ok; })();\n"
        "  return d ? w : 0;\n"
        "}\n"
    )
    _, report = run_pristine({"src/golf.py": py_source, "src/golf.ts": ts_source})
    py_hits = [
        (f["line"], f["severity"])
        for f in report["findings"]
        if f["check_id"] == "STR-25" and f["path"] == "src/golf.py"
    ]
    ts_hits = [
        (f["line"], f["severity"])
        for f in report["findings"]
        if f["check_id"] == "STR-25" and f["path"] == "src/golf.ts"
    ]
    assert py_hits == [(2, "error"), (3, "warning"), (5, "warning")]
    assert ts_hits == [(2, "error"), (4, "warning"), (5, "warning")]


def test_str25_requires_indented_python_bodies(run_pristine: RunPristine) -> None:
    source = """class Foo: pass
def foo() -> str: ...
if ready: run(); stop()
else: wait()
for item in items: process(item)
while active: tick()
try: execute()
except ValueError: recover()
def identity(
    value: str,
) -> str: return value
class Empty:
    pass
def stub() -> str:
    pass
if ready:  # comment
    a, b = pair if condition else fallback
match value:
    case 1: run()
    case _:
        stop()
"""
    _, report = run_pristine({"src/example.py": source})
    hits = [(f["line"], f["severity"]) for f in report["findings"] if f["check_id"] == "STR-25"]
    assert hits == [(line, "error") for line in (1, 2, 3, 4, 5, 6, 7, 8, 11, 19)]


def test_str25_rejects_only_function_body_ellipses_outside_stubs(run_pristine: RunPristine) -> None:
    source = '''class Reader(Protocol):
    def read(self) -> str: ...
    async def fetch(self) -> str:
        """Fetch a document."""
        ...  # placeholder
def stub():
    (...)
def select(array: tuple[str, ...]):
    return array[..., 0]
def value():
    return ...
def work():
    ...
    run()
'''
    _, report = run_pristine({"src/example.py": source, "src/api.pyi": "def read() -> str: ...\n"})
    hits = [f for f in report["findings"] if f["check_id"] == "STR-25"]
    assert [(f["path"], f["line"], f["severity"]) for f in hits] == [("src/example.py", n, "error") for n in (2, 5, 7)]
    assert all("indented 'pass'" in f["message"] for f in hits)


def test_str9_flags_vague_split_filenames(run_pristine: RunPristine) -> None:
    _, report = run_pristine({"pkg/service.py": "X = 1\n", "pkg/service_part2.py": "Y = 2\n"})
    hits = [(f["path"], f["severity"]) for f in report["findings"] if f["check_id"] == "STR-9"]
    assert hits == [("pkg/service_part2.py", "warning")]


def test_dep12_catches_unreachable_dead_module_islands(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.chdir(tmp_path)
    files = {
        "pyproject.toml": '[project.scripts]\nrun = "pkg.main:main"\n',
        "pkg/__init__.py": "",
        "pkg/main.py": "def main() -> int:\n    return 1\n",
        "pkg/island_a.py": "from pkg.island_b import b\nA = b\n",
        "pkg/island_b.py": "from pkg.island_a import A\nb = A\n",
    }
    for rel, text in files.items():
        p = tmp_path / rel
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_text(text)
    findings = check_dead_modules(["pkg/__init__.py", "pkg/main.py", "pkg/island_a.py", "pkg/island_b.py"])
    assert [(f.path, f.severity) for f in findings] == [
        ("pkg/island_a.py", Severity.WARNING),
        ("pkg/island_b.py", Severity.WARNING),
    ]
    assert all("dead import island" in f.message for f in findings)


def test_dep10_catches_duplicate_js_singleton_clients(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.chdir(tmp_path)
    (tmp_path / "package.json").write_text('{"name": "web"}')
    (tmp_path / "src").mkdir()
    (tmp_path / "src" / "a.ts").write_text(
        'import { PrismaClient } from "@prisma/client";\nexport const db = new PrismaClient();\n'
    )
    (tmp_path / "src" / "b.ts").write_text(
        'import { PrismaClient } from "@prisma/client";\nexport const db2 = new PrismaClient();\n'
    )
    findings = check_singleton_resources(["src/a.ts", "src/b.ts"])
    assert [(f.path, f.line, f.severity) for f in findings] == [
        ("src/a.ts", 2, Severity.ERROR),
        ("src/b.ts", 2, Severity.ERROR),
    ]


def test_dep15_checks_python_pyproject_dev_and_missing_deps(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.chdir(tmp_path)
    (tmp_path / "pyproject.toml").write_text(
        '[project]\nname = "demo"\ndependencies = ["httpx>=0.27"]\n'
        '[dependency-groups]\nworker = ["pyyaml>=6"]\ndev = ["pytest>=8"]\n'
    )
    (tmp_path / "demo").mkdir()
    (tmp_path / "demo" / "app.py").write_text("import httpx\nimport yaml\nimport pytest\nimport mystery_pkg\n")
    findings = check_declared_deps(["demo/app.py"])
    assert [(f.path, f.line, f.severity) for f in findings] == [
        ("demo/app.py", 3, Severity.ERROR),
        ("demo/app.py", 4, Severity.WARNING),
    ]


def test_dep14_checks_axios_and_ky_api_calls(run_pristine: RunPristine) -> None:
    files = {
        "backend/app.py": 'from fastapi import FastAPI\napp = FastAPI()\n@app.get("/api/users")\ndef users():\n    return []\n',
        "web/client.ts": 'import axios from "axios";\nexport const bad = () => axios.get("/api/missing");\n',
    }
    _, report = run_pristine(files)
    assert rule_findings(report, "DEP-14") == [(2, "warning")]
