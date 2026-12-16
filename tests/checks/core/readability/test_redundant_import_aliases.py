from tests.conftest import RunPristine, rule_findings

CHECK_ID = "STR-28"


def test_flags_plain_from_relative_and_multiple_self_aliases(run_pristine: RunPristine) -> None:
    source = (
        "import os as os\nfrom pkg import Foo as Foo\nfrom . import Bar as Bar\nimport sys as sys, pathlib as pathlib\n"
    )
    _, report = run_pristine({"exports.py": source})
    assert rule_findings(report, CHECK_ID) == [(1, "error"), (2, "error"), (3, "error"), (4, "error"), (4, "error")]


def test_flags_future_and_lazy_imports(run_pristine: RunPristine) -> None:
    source = (
        "from __future__ import annotations as annotations\nlazy import os as os\nlazy from pkg import Foo as Foo\n"
    )
    _, report = run_pristine({"exports.py": source})
    assert rule_findings(report, CHECK_ID) == [(1, "error"), (2, "error"), (3, "error")]


def test_flags_multiline_parenthesized_and_tab_separated_aliases(run_pristine: RunPristine) -> None:
    source = "from pkg import (\n    Foo as Foo,\n    Bar as Baz,\n    Baz as Baz,\n)\nimport os as\tos\n"
    _, report = run_pristine({"exports.py": source})
    assert rule_findings(report, CHECK_ID) == [(2, "error"), (4, "error"), (6, "error")]


def test_finding_message_names_the_alias_and_direct_import_fix(run_pristine: RunPristine) -> None:
    _, report = run_pristine({"exports.py": "from pkg import Foo as Foo\n"})
    messages = [finding["message"] for finding in report["findings"] if finding["check_id"] == CHECK_ID]
    assert messages == [
        (
            "Redundant Python import alias 'Foo as Foo' is banned; "
            "drop the redundant alias and import directly from the owning module"
        )
    ]


def test_allows_meaningful_aliases_and_exception_aliases(run_pristine: RunPristine) -> None:
    source = (
        "import pkg.mod as mod\n"
        "import pkg.mod as pkg\n"
        "from pkg import Foo as Bar\n"
        "import os as operating_system\n"
        "try:\n"
        "    run()\n"
        "except Err as Err:\n"
        "    raise\n"
    )
    _, report = run_pristine({"aliases.py": source})
    assert rule_findings(report, CHECK_ID) == []


def test_init_and_migrations_remain_visible_while_stubs_and_tests_are_exempt(run_pristine: RunPristine) -> None:
    source = "from pkg import Foo as Foo\n"
    _, report = run_pristine(
        {
            "__init__.py": source,
            "pkg/__init__.py": source,
            "alembic/versions/exports.py": source,
            "pkg/api.pyi": source,
            "tests/test_pkg.py": source,
            "tests/conftest.py": source,
        }
    )
    findings = [(finding["path"], finding["line"]) for finding in report["findings"] if finding["check_id"] == CHECK_ID]
    assert sorted(findings) == [("__init__.py", 1), ("alembic/versions/exports.py", 1), ("pkg/__init__.py", 1)]
    assert rule_findings(report, "STR-29") == []


def test_ignores_javascript_typescript_and_alias_text_outside_imports(run_pristine: RunPristine) -> None:
    _, report = run_pristine(
        {
            "exports.js": "import { Foo as Foo } from './pkg';\n",
            "exports.ts": "import type { Foo as Foo } from './pkg';\n",
            "text.py": 'TEXT = "import os as os"\n',
        }
    )
    assert rule_findings(report, CHECK_ID) == []
