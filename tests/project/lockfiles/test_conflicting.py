import pytest

from tests.project.conftest import RunProject, rule_findings
from tests.project.lockfiles.fixtures import CONTRACT


@pytest.mark.parametrize(
    ("lockfiles", "expected_list"),
    [
        (("package-lock.json", "pnpm-lock.yaml"), "package-lock.json, pnpm-lock.yaml"),
        (("npm-shrinkwrap.json", "yarn.lock"), "npm-shrinkwrap.json, yarn.lock"),
        (("yarn.lock", "bun.lock"), "bun.lock, yarn.lock"),
        (("bun.lock", "bun.lockb"), "bun.lock, bun.lockb"),
    ],
)
def test_conflicting_root_js_lockfiles_are_errors(
    run_project: RunProject, lockfiles: tuple[str, str], expected_list: str
) -> None:
    files = {"Makefile": CONTRACT, "package.json": '{"engines": {"node": "22"}}', **{name: "" for name in lockfiles}}
    _, report = run_project(files)
    assert rule_findings(report, "PROJ-4") == [
        (
            "error",
            f"conflicting JavaScript lockfiles ({expected_list}); keep a single package manager lockfile",
            1,
        )
    ]


def test_single_js_lockfile_and_distinct_directories_do_not_conflict(run_project: RunProject) -> None:
    files = {
        "Makefile": CONTRACT,
        "package.json": '{"engines": {"node": "22"}}',
        "pnpm-lock.yaml": "",
        "apps/web/package.json": "{}",
        "apps/web/package-lock.json": "",
    }
    _, report = run_project(files)
    assert rule_findings(report, "PROJ-4") == []


def test_conflicting_nested_js_lockfiles_are_reported(run_project: RunProject) -> None:
    files = {
        "Makefile": CONTRACT,
        "apps/web/package-lock.json": "",
        "apps/web/yarn.lock": "",
    }
    _, report = run_project(files)
    assert rule_findings(report, "PROJ-4") == [
        (
            "error",
            (
                "conflicting JavaScript lockfiles (apps/web/package-lock.json, apps/web/yarn.lock); "
                "keep a single package manager lockfile"
            ),
            1,
        )
    ]


def test_test_fixture_lockfiles_are_ignored(run_project: RunProject) -> None:
    files = {
        "Makefile": CONTRACT,
        "tests/fixtures/sample/package-lock.json": "",
        "tests/fixtures/sample/yarn.lock": "",
    }
    _, report = run_project(files)
    assert rule_findings(report, "PROJ-4") == []
