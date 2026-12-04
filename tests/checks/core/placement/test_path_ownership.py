from pathlib import Path

import pytest

from pristine.checks.core.placement.path_ownership import CHECK, check_path_ownership
from pristine.reports.findings import Finding, Severity
from pristine.syntax.parsing import parse_file


def _scan(path: str, code: str, language: str = "python") -> list[Finding]:
    return CHECK.run(parse_file(path, code, language))


def test_flags_python_hardcoded_paths_and_file_anchor() -> None:
    code = (
        "import os\n"
        "from pathlib import Path, PurePosixPath\n"
        'a = Path(".env")\n'
        'b = PurePosixPath("/etc/app.conf")\n'
        "c = Path(__file__)\n"
        'd = os.path.join(base, "data/users.json")\n'
        "e = os.path.abspath(__file__)\n"
        'f = os.path.expanduser("~/.config/app")\n'
        'g = open("data/report.csv", "r")\n'
        'h = open(file="secret.key")\n'
    )
    findings = _scan("src/app.py", code)
    assert [(f.line, f.check_id, f.severity) for f in findings] == [
        (3, "STR-14", Severity.ERROR),
        (5, "STR-14", Severity.ERROR),
        (6, "STR-14", Severity.ERROR),
        (7, "STR-14", Severity.ERROR),
        (8, "STR-14", Severity.ERROR),
        (9, "STR-14", Severity.ERROR),
        (10, "STR-14", Severity.ERROR),
    ]


def test_allows_python_variable_only_and_trivial_path_calls() -> None:
    code = (
        "import os\n"
        "from pathlib import Path\n"
        "a = Path(user_path)\n"
        'b = Path("")\n'
        'c = Path(".")\n'
        'd = Path("..")\n'
        "e = os.path.join(base, name)\n"
        'f = os.path.join(base, ".")\n'
        'g = open(target, "rb")\n'
        'h = a.open("rb")\n'
        'i = open(".")\n'
    )
    assert _scan("src/app.py", code) == []


def test_flags_script_hardcoded_paths_and_anchors() -> None:
    code = (
        'import path from "node:path";\n'
        'import { join as joinPath } from "path";\n'
        'const a = path.join(__dirname, "data.json");\n'
        'const b = path.resolve("/etc/app.conf");\n'
        "const c = joinPath(import.meta.dirname, name);\n"
        "const d = path.join(base, name);\n"
        'const e = path.join(base, ".");\n'
    )
    findings = _scan("src/app.ts", code, "typescript")
    assert [(f.line, f.check_id, f.severity) for f in findings] == [
        (3, "STR-14", Severity.ERROR),
        (4, "STR-14", Severity.ERROR),
        (5, "STR-14", Severity.ERROR),
    ]


def test_flags_commonjs_require_path_calls() -> None:
    code = (
        'const { resolve } = require("node:path");\n'
        'const out = resolve("dist/bundle.js");\n'
        "const dynamic = resolve(root, name);\n"
    )
    findings = _scan("src/build.js", code, "javascript")
    assert [(f.line, f.check_id, f.severity) for f in findings] == [(2, "STR-14", Severity.ERROR)]


@pytest.mark.parametrize(
    ("path", "language"),
    [
        ("src/paths.py", "python"),
        ("src/paths/files.py", "python"),
        ("tests/test_app.py", "python"),
        ("conftest.py", "python"),
        ("migrations/0001_initial.py", "python"),
        ("alembic/env.py", "python"),
        ("src/paths.ts", "typescript"),
        ("src/paths/index.ts", "typescript"),
        ("src/types.d.ts", "typescript"),
        ("src/app.test.ts", "typescript"),
    ],
)
def test_exempts_canonical_paths_tests_migrations_and_declarations(path: str, language: str) -> None:
    code = (
        'from pathlib import Path\nP = Path(".env")\n'
        if language == "python"
        else 'import path from "node:path";\nexport const p = path.join(__dirname, ".env");\n'
    )
    assert _scan(path, code, language) == []


def test_exempts_contract_path_files(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    (tmp_path / "pristine.toml").write_text('path_files = ["src/config/locations.py"]\n', encoding="utf-8")
    allowed = tmp_path / "src/config/locations.py"
    blocked = tmp_path / "src/config/other.py"
    allowed.parent.mkdir(parents=True, exist_ok=True)
    code = 'from pathlib import Path\nENV_PATH = Path(".env")\n'
    allowed.write_text(code, encoding="utf-8")
    blocked.write_text(code, encoding="utf-8")
    monkeypatch.chdir(tmp_path)
    assert check_path_ownership(parse_file("src/config/locations.py", code, "python")) == []
    findings = check_path_ownership(parse_file("src/config/other.py", code, "python"))
    assert [(f.line, f.check_id, f.severity) for f in findings] == [(2, "STR-14", Severity.ERROR)]


def test_ignores_array_path_join_without_import_and_flags_posix_win32_namespaces() -> None:
    array_join = 'const path = ["a", "b"];\nconst joined = path.join("/");\n'
    assert _scan("src/format.ts", array_join, "typescript") == []

    namespaced = (
        'import path from "node:path";\n'
        'const a = path.posix.join("etc", "app.conf");\n'
        'const b = path.win32.resolve("data/out.json");\n'
        "const c = path.posix.join(base, name);\n"
    )
    findings = _scan("src/files.ts", namespaced, "typescript")
    assert [(f.line, f.check_id, f.severity) for f in findings] == [
        (2, "STR-14", Severity.ERROR),
        (3, "STR-14", Severity.ERROR),
    ]
