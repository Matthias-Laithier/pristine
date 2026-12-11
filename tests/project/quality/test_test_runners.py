import json

import pytest

from tests.project.conftest import RunProject, rule_findings


def gate_files(check_recipe: str, scripts: dict[str, str] | None = None) -> dict[str, str]:
    files = {"Makefile": f"dev:\n\t./dev\ncheck:\n\t{check_recipe}\n\tpristine check .\ncheck-all: check\n"}
    if scripts is not None:
        files["package.json"] = json.dumps({"engines": {"node": ">=22"}, "scripts": scripts})
    return files


@pytest.mark.parametrize(
    ("recipe", "scripts"),
    [
        ("vitest", None),
        ("npx vitest", None),
        ("pnpm exec vitest", None),
        ("yarn vitest", None),
        ("bunx vitest src/app.test.ts", None),
        ("npm test", {"test": "vitest"}),
        ("pnpm test", {"test": "vitest"}),
        ("vitest run --watch", None),
        ("npm run check -- --run", {"check": "vitest && eslint ."}),
    ],
)
def test_bare_vitest_in_make_check_is_flagged(
    run_project: RunProject, recipe: str, scripts: dict[str, str] | None
) -> None:
    _, report = run_project(gate_files(recipe, scripts))
    assert rule_findings(report, "PROJ-2") == [
        (
            "error",
            (
                "make check runs vitest without 'run', '--run', or CI=true/CI=1, "
                "which launches interactive watch mode and can hang automated runs"
            ),
            3,
        )
    ]


@pytest.mark.parametrize(
    ("recipe", "scripts"),
    [
        ("vitest run", None),
        ("npx vitest --run", None),
        ("CI=true vitest", None),
        ("CI=1 npx vitest", None),
        ("cross-env CI=true vitest", None),
        ("CI=true npm test", {"test": "vitest"}),
        ("npm test -- --run", {"test": "vitest"}),
        ("npm test", {"test": "vitest run"}),
        ("yarn vitest", {"vitest": "vitest run"}),
    ],
)
def test_non_interactive_vitest_passes(run_project: RunProject, recipe: str, scripts: dict[str, str] | None) -> None:
    _, report = run_project(gate_files(recipe, scripts))
    assert rule_findings(report, "PROJ-2") == []


@pytest.mark.parametrize(
    ("recipe", "scripts"),
    [
        ("jest --watch", None),
        ("jest --watchAll", None),
        ("npx jest --watchAll=true", None),
        ("npm test", {"test": "jest --watch"}),
        ("pnpm test", {"test": "jest --watchAll"}),
        ("jest --watch --watchAll=false", None),
    ],
)
def test_jest_watch_flags_in_make_check_are_flagged(
    run_project: RunProject, recipe: str, scripts: dict[str, str] | None
) -> None:
    _, report = run_project(gate_files(recipe, scripts))
    assert rule_findings(report, "PROJ-2") == [
        (
            "error",
            (
                "make check runs jest in watch mode (--watch/--watchAll), "
                "which hangs automated runs; remove watch flags or pass --watchAll=false"
            ),
            3,
        )
    ]


@pytest.mark.parametrize(
    ("recipe", "scripts"),
    [
        ("jest", None),
        ("npx jest --watchAll=false", None),
        ("jest --watchAll --watchAll=false", None),
        ("npm test -- --watchAll=false", {"test": "jest --watchAll"}),
    ],
)
def test_non_watch_jest_passes(run_project: RunProject, recipe: str, scripts: dict[str, str] | None) -> None:
    _, report = run_project(gate_files(recipe, scripts))
    assert rule_findings(report, "PROJ-2") == []
