import json

from tests.project.conftest import RunProject, rule_findings
from tests.project.quality_manifests import ESLINT_CONFIG, PACKAGE

PYPROJECT = (
    '[project]\nname = "app"\nrequires-python = ">=3.13"\n\n[dependency-groups]\n'
    'dev = ["ruff>=0.6", "MyPy[reports]==1.0"]\n\n[tool.ruff.lint]\n'
    'extend-select = ["S", "ASYNC", "DTZ", "G", "T20", "FBT", "BLE", "ARG", "ERA", "B", "UP", "RUF", "PLC0415"]\n'
)
PYTHON_MAKEFILE = (
    "RUN := uv run --project app\n"
    "dev:\n\t./run\n"
    "check: format-check lint\n\t$(RUN) mypy --strict app\n\tpristine check .\n"
    "check-all: check\n"
    "format-check:\n\t@$(RUN) ruff format {format_mode} app\n"
    "lint:\n\tcd app && $(RUN) ruff check .\n"
)
JAVASCRIPT_MAKEFILE = (
    "dev:\n\tnpm start\ncheck:\n\tnpm run verify\n\tpnpm typecheck\n\tpristine check .\ncheck-all: check\n"
)


def test_python_gate_followed_through_targets_and_variables(run_project: RunProject) -> None:
    exit_code, report = run_project(
        {"pyproject.toml": PYPROJECT, "Makefile": PYTHON_MAKEFILE.format(format_mode="--check")}
    )
    assert (exit_code, report["findings"]) == (0, [])


def test_wrapper_flags_precede_the_child_program(run_project: RunProject) -> None:
    files = {"pyproject.toml": PYPROJECT, "Makefile": PYTHON_MAKEFILE}
    files["Makefile"] = files["Makefile"].replace(
        "\t$(RUN) mypy --strict app",
        "\tuv run --all-extras --project app mypy --strict app",
    )
    files["Makefile"] = files["Makefile"].format(format_mode="--check")
    exit_code, report = run_project(files)
    assert (exit_code, report["findings"]) == (0, [])


def test_formatter_must_run_in_check_mode(run_project: RunProject) -> None:
    _, report = run_project({"pyproject.toml": PYPROJECT, "Makefile": PYTHON_MAKEFILE.format(format_mode="")})
    assert rule_findings(report, "PROJ-3") == [
        (
            "error",
            (
                "make check does not run the formatter in check mode, verifying formatting without rewriting files "
                "(configured: ruff)"
            ),
            4,
        )
    ]


def test_python_project_without_tools(run_project: RunProject) -> None:
    _, report = run_project({"pyproject.toml": '[project]\nname = "app"\n'})
    assert [message.split(";")[0] for _, message, _ in rule_findings(report, "PROJ-3")] == [
        "no Python formatter configured",
        "no Python linter configured",
        "no Python type checker configured",
    ]


def test_javascript_gate_resolves_package_scripts(run_project: RunProject) -> None:
    files = {
        "package.json": json.dumps(PACKAGE),
        ".eslintrc.json": ESLINT_CONFIG,
        "Makefile": JAVASCRIPT_MAKEFILE,
    }
    exit_code, report = run_project(files)
    assert (exit_code, report["findings"]) == (0, [])


def test_typescript_needs_a_type_checker_run(run_project: RunProject) -> None:
    files = {
        "package.json": json.dumps(PACKAGE),
        ".eslintrc.json": ESLINT_CONFIG,
        "Makefile": JAVASCRIPT_MAKEFILE.replace("\tpnpm typecheck\n", ""),
    }
    _, report = run_project(files)
    assert [message for _, message, _ in rule_findings(report, "PROJ-3")] == [
        "make check does not run the type checker (configured: tsc)"
    ]


def test_invalid_manifest_is_listed_as_unchecked(run_project: RunProject) -> None:
    _, report = run_project({"Makefile": JAVASCRIPT_MAKEFILE, "package.json": "{"})
    assert rule_findings(report, "PROJ-3") == []
    assert [entry["reason"].split(":")[0] for entry in report["unchecked"]] == ["invalid package.json"]


def test_configured_architecture_contract_must_run_in_make_check(run_project: RunProject) -> None:
    pyproject = PYPROJECT + '\n[tool.importlinter]\nroot_package = "app"\n'
    makefile = PYTHON_MAKEFILE.format(format_mode="--check")
    _, report = run_project({"pyproject.toml": pyproject, "Makefile": makefile})
    assert rule_findings(report, "PROJ-3") == [
        ("error", "make check does not run the architecture contract checker (configured: lint-imports)", 4)
    ]
    makefile = makefile.replace("check-all: check\n", "\t$(RUN) lint-imports\ncheck-all: check\n")
    exit_code, report = run_project({"pyproject.toml": pyproject, "Makefile": makefile})
    assert (exit_code, report["findings"]) == (0, [])
