import tomllib
from dataclasses import dataclass

from pristine.project.automation import CHECK_ID, is_configured
from pristine.project.repository.loading import Project
from pristine.project.repository.manifests import array, table
from pristine.project.repository.tools import TOOLS_BY_NAME, Ecosystem
from pristine.project.strictness.strictness import (
    UnverifiedConfigError,
    resolve_local_relative,
    unverified_finding,
)
from pristine.reports.findings import Finding, Severity

RUFF = TOOLS_BY_NAME["ruff"]
REQUIRED_RULES = ("S", "ASYNC", "DTZ", "G", "T20", "FBT", "BLE", "ARG", "ERA", "B", "UP", "RUF", "PLC0415")
RULE_SATISFIERS = {"PLC0415": ("PLC0415", "PLC", "PL")}
RUFF_FIX = 'select or extend-select the S, ASYNC, DTZ, G, T20, FBT, BLE, ARG, ERA, B, UP, RUF, and PLC0415 rule sets (or "ALL")'
UNIVERSAL_PER_FILE_PATTERNS = frozenset(
    {"*", "**", "*.py", "**/*.py", "src/**", "src/**/*.py", "src/*.py", "app/**", "app/**/*.py", "app/*.py"}
)
BROAD_RUFF_EXCLUDES = frozenset({"*", "**", "*.py", "**/*.py", "src", "src/*", "src/**", "app", "app/*", "app/**"})
PYPROJECT = "pyproject.toml"
RESET_BY_SELECT = frozenset({"ignore", "extend-select", "extend-ignore"})


@dataclass(frozen=True)
class _CachedSettings:
    value: dict[str, object]


def config_path(project: Project) -> str:
    return next((name for name in (*RUFF.config_files, PYPROJECT) if name in project.entries), PYPROJECT)


def _read_ruff_table(project: Project, path: str) -> dict[str, object]:
    if path == PYPROJECT and (manifest := project.root_manifest(Ecosystem.PYTHON)) is not None:
        return table(manifest.settings, "ruff")
    text = project.reader.text(path)
    if text is None:
        raise UnverifiedConfigError(path, f"{path} is unreadable")
    try:
        document = tomllib.loads(text)
    except tomllib.TOMLDecodeError as error:
        raise UnverifiedConfigError(path, f"{path} is not valid TOML ({error})") from error
    return (
        table(table(document, "tool"), "ruff") if path.rsplit("/", 1)[-1] == PYPROJECT else dict[str, object](document)
    )


def lint_settings(project: Project, path: str, visited: frozenset[str]) -> dict[str, object]:
    cache_key = f"ruff:{path}"
    if not visited and isinstance(cached := project.cache.get(cache_key), _CachedSettings):
        return cached.value
    if path in visited:
        raise UnverifiedConfigError(path, f"the extend chain of {path} is circular")
    settings = _read_ruff_table(project, path)
    extended = settings.get("extend")
    if extended is not None and not isinstance(extended, str):
        raise UnverifiedConfigError(path, f"the extend setting of {path} is not a path")
    result = (
        settings
        if extended is None
        else merged_settings(
            lint_settings(project, resolve_local_relative(project, path, extended), visited | {path}), settings
        )
    )
    if not visited:
        project.cache[cache_key] = _CachedSettings(result)
    return result


def merged_settings(base: dict[str, object], settings: dict[str, object]) -> dict[str, object]:
    if "lint" not in settings:
        return {**base, **settings}
    child, parent = table(settings, "lint"), table(base, "lint")
    inherited = (
        {key: value for key, value in parent.items() if key not in RESET_BY_SELECT}
        if "select" in child
        else dict(parent)
    )
    lint = {**inherited, **child}
    for key in ("extend-select", "extend-ignore"):
        lint[key] = [*array(inherited, key), *array(child, key)]
    lint["extend-per-file-ignores"] = _merge_per_file(
        table(parent, "extend-per-file-ignores"), table(child, "extend-per-file-ignores")
    )
    return {**base, **settings, "lint": lint}


def _merge_per_file(parent: dict[str, object], child: dict[str, object]) -> dict[str, object]:
    accumulated = dict(parent)
    for pattern, rules in child.items():
        inherited = accumulated.get(pattern)
        accumulated[pattern] = (
            [*inherited, *rules] if isinstance(inherited, list) and isinstance(rules, list) else rules
        )
    return accumulated


def _rule_satisfied(rule: str, selected: set[str], ignored: set[str], *, select_all: bool) -> bool:
    codes = RULE_SATISFIERS.get(rule, (rule,))
    return (select_all or not selected.isdisjoint(codes)) and ignored.isdisjoint(codes)


def missing_rules(settings: dict[str, object]) -> list[str]:
    lint = table(settings, "lint")
    selected = {r for r in (*array(lint, "select"), *array(lint, "extend-select")) if isinstance(r, str)}
    ignored = {r for r in (*array(lint, "ignore"), *array(lint, "extend-ignore")) if isinstance(r, str)}
    mappings = (table(lint, "per-file-ignores"), table(lint, "extend-per-file-ignores"))
    ignored.update(
        rule
        for mapping in mappings
        for pattern, rules in mapping.items()
        if pattern in UNIVERSAL_PER_FILE_PATTERNS and isinstance(rules, list)
        for rule in rules
        if isinstance(rule, str)
    )
    select_all = "ALL" in selected and "ALL" not in ignored
    return [rule for rule in REQUIRED_RULES if not _rule_satisfied(rule, selected, ignored, select_all=select_all)]


def _has_broad_exclude(settings: dict[str, object]) -> bool:
    excludes = (*array(settings, "exclude"), *array(settings, "extend-exclude"))
    return any(isinstance(p, str) and p.strip().rstrip("/") in BROAD_RUFF_EXCLUDES for p in excludes)


def ruff_shortfall(project: Project) -> list[Finding]:
    manifest = project.root_manifest(RUFF.ecosystem)
    if manifest is None or not is_configured(RUFF, [manifest], project.entries):
        return []
    path = config_path(project)
    try:
        settings = lint_settings(project, path, frozenset())
        missing = missing_rules(settings)
    except UnverifiedConfigError as error:
        return [
            unverified_finding(
                project, error.path, f"cannot verify that the Ruff rule sets are configured: {error.reason}"
            )
        ]
    findings: list[Finding] = []
    if _has_broad_exclude(settings):
        msg = "Ruff excludes source directories broadly; remove broad source patterns from exclude/extend-exclude"
        findings.append(Finding(project.shown(path), 1, CHECK_ID, Severity.ERROR, msg))
    if missing:
        message = f"Ruff does not enable the required rule sets ({', '.join(missing)}); {RUFF_FIX}"
        findings.append(Finding(project.shown(path), 1, CHECK_ID, Severity.ERROR, message))
    return findings
