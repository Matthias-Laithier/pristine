import pytest

from tests.conftest import RunPristine, rule_findings

CHECK_ID = "STR-29"


def test_flags_import_only_module_once_at_first_from_import(run_pristine: RunPristine) -> None:
    source = (
        '"""Exports."""\n'
        "# comment\n"
        "from __future__ import annotations\n"
        "import os\n"
        "from .models import Model\n"
        "from pkg import (\n"
        "    Foo,\n"
        "    Bar,\n"
        ")\n"
    )
    _, report = run_pristine({"api.py": source})
    assert rule_findings(report, CHECK_ID) == [(5, "error")]


def test_flags_lazy_imports_relative_imports_and_multiple_aliases(run_pristine: RunPristine) -> None:
    source = "lazy import os\nlazy from pkg import Foo as Foo, Bar as Bar\nfrom . import Baz\npass\n"
    _, report = run_pristine({"api.py": source})
    assert rule_findings(report, CHECK_ID) == [(2, "error")]


@pytest.mark.parametrize(
    "source",
    [
        '"""Exports."""\n"""Second string."""\nfrom pkg import Foo\n',
        '"""Exports."""\nfrom pkg import Foo\n"""Second string."""\n',
    ],
    ids=["before-import", "after-import"],
)
def test_does_not_ignore_a_second_standalone_string(run_pristine: RunPristine, source: str) -> None:
    _, report = run_pristine({"api.py": source})
    assert rule_findings(report, CHECK_ID) == []


@pytest.mark.parametrize(
    ("path", "source"),
    [
        ("tables.py", "import pkg.models\n"),
        ("aliases.py", "import pkg.mod as mod\nimport pkg.mod as pkg\n"),
        ("future.py", "from __future__ import annotations\n"),
        ("future_alias.py", "from __future__ import annotations as annotations\n"),
        ("future_and_import.py", "from __future__ import annotations\nimport pkg.models\n"),
    ],
    ids=["side-effects", "aliases", "future", "future-alias", "future-and-import"],
)
def test_requires_a_regular_from_import(run_pristine: RunPristine, path: str, source: str) -> None:
    _, report = run_pristine({path: source})
    assert rule_findings(report, CHECK_ID) == []


@pytest.mark.parametrize(
    "source",
    [
        "from pkg import Foo\nVALUE = 1\n",
        "from pkg import Foo\n\ndef load():\n    return Foo\n",
        "from pkg import Foo\nif TYPE_CHECKING:\n    from other import Bar\n",
        "__all__ = ['Foo']\nfrom pkg import Foo\n",
    ],
    ids=["assignment", "function", "conditional", "dunder-all"],
)
def test_rejects_modules_with_other_executable_statements(run_pristine: RunPristine, source: str) -> None:
    _, report = run_pristine({"api.py": source})
    assert rule_findings(report, CHECK_ID) == []


@pytest.mark.parametrize(
    "path",
    [
        "__init__.py",
        "pkg/__init__.py",
        "pkg\\__init__.py",
        "pkg/api.pyi",
        "tests/test_pkg.py",
        "tests/conftest.py",
        "alembic/versions/api.py",
        "migrate/api.py",
        "db/migrations/api.py",
        "db/MigrationHelpers/api.py",
    ],
)
def test_exempt_paths_are_ignored(run_pristine: RunPristine, path: str) -> None:
    _, report = run_pristine({path: "from pkg import Foo\n"})
    assert rule_findings(report, CHECK_ID) == []


def test_ignores_javascript_and_typescript(run_pristine: RunPristine) -> None:
    _, report = run_pristine(
        {
            "api.js": 'import { Foo } from "./pkg";\n',
            "api.ts": 'import type { Foo } from "./pkg";\n',
        }
    )
    assert rule_findings(report, CHECK_ID) == []


def test_finding_message_explains_removing_the_barrel(run_pristine: RunPristine) -> None:
    _, report = run_pristine({"api.py": "from pkg import Foo\n"})
    messages = [finding["message"] for finding in report["findings"] if finding["check_id"] == CHECK_ID]
    assert messages == [
        "Pure Python re-export module is banned; remove the barrel and import directly from the owning modules"
    ]
