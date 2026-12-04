import pytest

from tests.project.conftest import RunProject
from tests.project.linting.lint_cases import lint_messages, with_python_lint_config


def shortfall(missing: str) -> str:
    return (
        f"Ruff does not enable the required rule sets ({missing}); select or extend-select the S, ASYNC, DTZ, G, "
        'T20, FBT, BLE, ARG, and ERA rule sets (or "ALL")'
    )


def test_ruff_requires_all_required_rule_sets(run_project: RunProject) -> None:
    assert lint_messages(with_python_lint_config('[tool.ruff.lint]\nselect = ["S"]\n'), run_project) == [
        shortfall("ASYNC, DTZ, G, T20, FBT, BLE, ARG, ERA")
    ]


def test_ruff_accepts_all_targeted_ignores_and_inheritance(run_project: RunProject) -> None:
    files = {
        **with_python_lint_config(
            '[tool.ruff]\nextend = "./ruff-base.toml"\n[tool.ruff.lint]\nextend-select = ["S"]\n'
        ),
        "ruff-base.toml": 'extend = "./ruff-defaults.toml"\n[lint]\nextend-select = ["ASYNC", "DTZ", "G", "T20", "FBT", "BLE", "ARG", "ERA"]\n[lint.per-file-ignores]\n"tests/**" = ["S101"]\n',
        "ruff-defaults.toml": '[lint]\nextend-select = ["S"]\n',
    }
    assert lint_messages(files, run_project) == []


def test_ruff_accumulates_inherited_extended_per_file_ignores(run_project: RunProject) -> None:
    files = {
        **with_python_lint_config(
            '[tool.ruff]\nextend = "config/ruff.toml"\n'
            '[tool.ruff.lint]\nselect = ["ALL"]\n'
            '[tool.ruff.lint.extend-per-file-ignores]\n"*" = ["D100"]\n'
        ),
        "config/ruff.toml": '[lint]\nselect = ["ALL"]\n[lint.extend-per-file-ignores]\n"*" = ["S"]\n',
    }
    expected = shortfall("S")
    assert [message for message in lint_messages(files, run_project) if message == expected] == [expected]


def test_ruff_global_ignore_disables_all_selection(run_project: RunProject) -> None:
    files = with_python_lint_config('[tool.ruff.lint]\nextend-select = ["ALL"]\nignore = ["S"]\n')
    assert lint_messages(files, run_project) == [shortfall("S")]


def test_ruff_dynamic_config_is_explicitly_unverifiable(run_project: RunProject) -> None:
    files = with_python_lint_config('[tool.ruff]\nextend = "ruff-${mode}.toml"\n')
    _, report = run_project(files)
    finding = next(finding for finding in report["findings"] if finding["check_id"] == "PROJ-3")
    assert finding["kind"] == "verification"
    assert finding["message"] == (
        "cannot verify that the Ruff rule sets are configured: pyproject.toml refers to ruff-${mode}.toml, "
        "which is not a file of the repository"
    )


@pytest.mark.parametrize(
    ("files", "expected"),
    [
        (
            with_python_lint_config('[tool.ruff]\nextend = "../outside.toml"\n'),
            [
                (
                    "cannot verify that the Ruff rule sets are configured: pyproject.toml refers to ../outside.toml, "
                    "which is not a file of the repository"
                )
            ],
        ),
        (
            with_python_lint_config(
                '[tool.ruff]\nextend = "./ruff-base.toml"\n',
                {"ruff-base.toml": '[lint]\nselect = ["ALL"]\nignore = ["S"]\n'},
            ),
            [shortfall("S")],
        ),
        (
            with_python_lint_config(
                '[tool.ruff]\nextend = "./ruff-base.toml"\n[tool.ruff.lint]\nselect = ["ALL"]\n',
                {"ruff-base.toml": '[lint]\nselect = ["ALL"]\nignore = ["S"]\n'},
            ),
            [],
        ),
        (
            with_python_lint_config(
                '[tool.ruff]\nextend = "./ruff-base.toml"\n[tool.ruff.lint]\nselect = ["S"]\n',
                {
                    "ruff-base.toml": '[lint]\nselect = ["S"]\nextend-select = ["ASYNC", "DTZ", "G", "T20", "FBT", "BLE", "ARG", "ERA"]\n'
                },
            ),
            [shortfall("ASYNC, DTZ, G, T20, FBT, BLE, ARG, ERA")],
        ),
        (
            with_python_lint_config(
                '[tool.ruff]\nextend = "./ruff-base.toml"\n[tool.ruff.lint]\nselect = ["ALL"]\n',
                {"ruff-base.toml": '[lint]\nselect = ["ALL"]\nextend-ignore = ["S"]\n'},
            ),
            [],
        ),
        (
            with_python_lint_config('[tool.ruff.lint]\nselect = ["ALL"]\nignore = ["ALL"]\n'),
            [shortfall("S, ASYNC, DTZ, G, T20, FBT, BLE, ARG, ERA")],
        ),
        (
            with_python_lint_config(
                '[tool.ruff.lint]\nselect = ["S", "ASYNC", "DTZ", "G", "T20", "FBT", "BLE", "ARG", "ERA"]\nignore = ["ALL"]\n'
            ),
            [],
        ),
        (
            with_python_lint_config('[tool.ruff.lint]\nextend-select = ["ALL"]\nextend-ignore = ["S"]\n'),
            [shortfall("S")],
        ),
        (
            with_python_lint_config(
                '[tool.ruff.lint]\nselect = ["S", "ASYNC", "DTZ", "G", "T20", "FBT", "BLE", "ARG", "ERA"]\nper-file-ignores = {"*" = ["S"]}\n'
            ),
            [shortfall("S")],
        ),
    ],
)
def test_ruff_rule_proofs(run_project: RunProject, files: dict[str, str], expected: list[str]) -> None:
    assert lint_messages(files, run_project) == expected


def test_ruff_extends_nested_pyproject_and_preserves_child_top_level_settings(run_project: RunProject) -> None:
    files = {
        **with_python_lint_config(
            '[tool.ruff]\nextend = "config/pyproject.toml"\nexclude = ["generated"]\n',
            {
                "config/pyproject.toml": (
                    '[tool.ruff.lint]\nselect = ["S", "ASYNC", "DTZ", "G", "T20", "FBT", "BLE", "ARG", "ERA"]\n'
                )
            },
        )
    }
    assert lint_messages(files, run_project) == []
