import json

import pytest

from tests.project.conftest import RunProject

PACKAGE = json.dumps({"engines": {"node": "22"}, "devDependencies": {"typescript": "5"}})
ADVISORY_OPTIONS = ("noUncheckedIndexedAccess", "verbatimModuleSyntax", "erasableSyntaxOnly", "noImplicitOverride")


def advisory_findings(files: dict[str, str], run_project: RunProject) -> list[tuple[str, str]]:
    _, report = run_project(files)
    return [
        (finding["severity"], finding["message"])
        for finding in report["findings"]
        if finding["check_id"] == "PROJ-3" and any(option in finding["message"] for option in ADVISORY_OPTIONS)
    ]


def test_minimal_strict_tsconfig_requires_unchecked_indexed_access(run_project: RunProject) -> None:
    files = {"package.json": PACKAGE, "tsconfig.json": '{"compilerOptions": {"strict": true}}'}
    expected = (
        'TypeScript does not enable "noUncheckedIndexedAccess"; set "noUncheckedIndexedAccess": true in compilerOptions'
    )
    assert advisory_findings(files, run_project) == [("warning", expected)]


@pytest.mark.parametrize(
    ("compiler_options", "extra", "expected_substrings"),
    [
        ({"strict": True, "noUncheckedIndexedAccess": False}, {}, ["noUncheckedIndexedAccess"]),
        (
            {"strict": True, "noUncheckedIndexedAccess": True, "verbatimModuleSyntax": False},
            {},
            ["verbatimModuleSyntax"],
        ),
        (
            {
                "strict": True,
                "noUncheckedIndexedAccess": True,
                "verbatimModuleSyntax": False,
                "isolatedModules": False,
            },
            {"vite.config.ts": "export default {};\n"},
            ["Vite TypeScript project", "verbatimModuleSyntax", "isolatedModules"],
        ),
        (
            {"strict": True, "noUncheckedIndexedAccess": True, "erasableSyntaxOnly": False},
            {},
            ["erasableSyntaxOnly"],
        ),
        (
            {"strict": True, "noUncheckedIndexedAccess": True, "noImplicitOverride": False},
            {},
            ["noImplicitOverride"],
        ),
        (
            {"strict": True, "noUncheckedIndexedAccess": True, "verbatimModuleSyntax": True},
            {"vite.config.ts": "export default {};\n"},
            [],
        ),
        ({"strict": False, "noUncheckedIndexedAccess": False}, {}, []),
    ],
)
def test_typescript_strict_advisories(
    run_project: RunProject,
    compiler_options: dict[str, object],
    extra: dict[str, str],
    expected_substrings: list[str],
) -> None:
    files = {"package.json": PACKAGE, "tsconfig.json": json.dumps({"compilerOptions": compiler_options}), **extra}
    findings = advisory_findings(files, run_project)
    if not expected_substrings:
        assert findings == []
        return
    [(severity, message)] = findings
    assert severity == "warning"
    assert all(token in message for token in expected_substrings)


def test_typescript_advisories_follow_extends_and_child_overrides(run_project: RunProject) -> None:
    base = {"compilerOptions": {"strict": True, "noUncheckedIndexedAccess": False}}
    inherited = {
        "package.json": PACKAGE,
        "tsconfig.json": '{"extends": "./config/base.json"}',
        "config/base.json": json.dumps(base),
    }
    assert len(advisory_findings(inherited, run_project)) == 1
    overridden = {
        **inherited,
        "tsconfig.json": '{"extends": "./config/base.json", "compilerOptions": {"noUncheckedIndexedAccess": true}}',
    }
    assert advisory_findings(overridden, run_project) == []
