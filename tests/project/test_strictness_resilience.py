import json

from tests.project.conftest import RunProject, rule_findings
from tests.project.quality_manifests import ESLINT_CONFIG, PACKAGE

PYRIGHT_MANIFEST = (
    '[project]\nname = "app"\nrequires-python = ">=3.12"\n[dependency-groups]\ndev = ["ruff>=0.6", "pyright>=1.1"]\n'
)
PYRIGHT_MAKEFILE = (
    "dev:\n\tpython -m app\ncheck:\n\truff format --check .\n\truff check .\n\tpyright .\ncheck-all: check\n"
)
TS_MAKEFILE = "dev:\n\tnpm run dev\ncheck:\n\tnpm run lint\n\tnpm run typecheck\ncheck-all: check\n"


def test_pyright_non_string_type_checking_mode_does_not_crash(run_project: RunProject) -> None:
    files = {
        "pyproject.toml": PYRIGHT_MANIFEST,
        "Makefile": PYRIGHT_MAKEFILE,
        "pyrightconfig.json": json.dumps({"typeCheckingMode": []}),
    }
    _, report = run_project(files)
    assert any("typeCheckingMode" in message for _, message, _ in rule_findings(report, "PROJ-3"))


def test_typescript_advisories_survive_unverified_extended_option(run_project: RunProject) -> None:
    files = {
        "package.json": json.dumps(PACKAGE),
        ".eslintrc.json": ESLINT_CONFIG,
        "Makefile": TS_MAKEFILE,
        "tsconfig.json": json.dumps(
            {
                "extends": "@tsconfig/node22/tsconfig.json",
                "compilerOptions": {"strict": True, "noUncheckedIndexedAccess": False},
            }
        ),
    }
    _, report = run_project(files)
    warnings = [message for severity, message, _ in rule_findings(report, "PROJ-3") if severity == "warning"]
    assert any("noUncheckedIndexedAccess" in message for message in warnings)


def test_typescript_advisories_skip_unverified_omitted_unchecked_indexed_access(run_project: RunProject) -> None:
    files = {
        "package.json": json.dumps(PACKAGE),
        ".eslintrc.json": ESLINT_CONFIG,
        "Makefile": TS_MAKEFILE,
        "tsconfig.json": json.dumps(
            {"extends": "@tsconfig/strictest/tsconfig.json", "compilerOptions": {"strict": True}}
        ),
    }
    _, report = run_project(files)
    warnings = [message for severity, message, _ in rule_findings(report, "PROJ-3") if severity == "warning"]
    assert not any("noUncheckedIndexedAccess" in message for message in warnings)
