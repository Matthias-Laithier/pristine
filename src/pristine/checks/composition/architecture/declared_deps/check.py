from pristine.checks.composition.architecture.declared_deps.python import check_python_declared_deps
from pristine.checks.composition.architecture.declared_deps.scripts import CHECK_ID, check_script_declared_deps
from pristine.checks.definitions import PathCheck
from pristine.reports.findings import Finding

SUMMARY = (
    "Production JS/TS and Python files importing packages listed only as dev dependencies (error) or missing from "
    "package.json / pyproject.toml altogether (warning). Skips stdlib/Node builtins, local modules, TYPE_CHECKING "
    "and ImportError-guarded optional imports, URLs, tsconfig path aliases, configs, scripts, stories, tests, and .d.ts."
)


def check_declared_deps(paths: list[str]) -> list[Finding]:
    return sorted(
        [*check_script_declared_deps(paths), *check_python_declared_deps(paths)],
        key=lambda f: (f.path, f.line, f.message),
    )


CHECK = PathCheck(CHECK_ID, "Declared Package Dependencies", SUMMARY, check_declared_deps)
