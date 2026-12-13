from pristine.project.automation import CHECK_ID, is_configured, is_typescript
from pristine.project.repository.loading import Project
from pristine.project.repository.manifests import table
from pristine.project.repository.tools import TOOLS_BY_NAME
from pristine.project.strictness.linting.typescript import react_declared
from pristine.project.strictness.strictness import (
    UnverifiedConfigError,
    read_json_config,
    resolve_local_relative,
    string_list,
    unverified_finding,
)
from pristine.reports.findings import Finding, Severity

BIOME = TOOLS_BY_NAME["biome"]
BIOME_CONFIGS = ("biome.json", "biome.jsonc")
ENABLED_LEVELS = frozenset({"error", "warn", "on"})
BROAD_BIOME_IGNORES = frozenset({"*", "**", "**/*", "src", "src/*", "src/**", "app", "app/*", "app/**"})
BIOME_FIX = (
    "enable linter.rules.recommended = true with noExplicitAny "
    "(plus useExhaustiveDependencies and a11y in React projects)"
)


def _biome_configured(project: Project) -> bool:
    manifest = project.root_manifest(BIOME.ecosystem)
    return (
        manifest is not None
        and is_typescript(project, project.manifests[BIOME.ecosystem])
        and is_configured(BIOME, [manifest], project.entries)
    )


def _merge_tables(base: dict[str, object], child: dict[str, object]) -> dict[str, object]:
    merged = dict(base)
    for key, value in child.items():
        prior = merged.get(key)
        merged[key] = _merge_tables(prior, value) if isinstance(prior, dict) and isinstance(value, dict) else value
    return merged


def _load_biome_config(project: Project, path: str, visited: frozenset[str]) -> dict[str, object]:
    if path in visited:
        raise UnverifiedConfigError(path, f"the extends chain of {path} is circular")
    document = read_json_config(project, path)
    bases = string_list(document, "extends")
    if not bases:
        return document
    merged: dict[str, object] = {}
    for name in bases:
        if not name.startswith(("./", "../")):
            raise UnverifiedConfigError(path, f"{path} extends {name}, which is not a local file")
        target = resolve_local_relative(project, path, name)
        merged = _merge_tables(merged, _load_biome_config(project, target, visited | {path}))
    return _merge_tables(merged, document)


def _biome_rule_enabled(value: object) -> bool:
    if isinstance(value, str):
        return value in ENABLED_LEVELS
    if isinstance(value, dict):
        level = value.get("level")
        return isinstance(level, str) and level in ENABLED_LEVELS
    return False


def _group_active(group_value: object, *, inherited: bool, rule_name: str | None = None) -> bool:
    if group_value == "off":
        return False
    if group_value == "on":
        return True
    if not isinstance(group_value, dict):
        return inherited
    if rule_name is not None and rule_name in group_value:
        return _biome_rule_enabled(group_value[rule_name])
    flags = [value for key in ("all", "recommended") if isinstance(value := group_value.get(key), bool)]
    return any(flags) if flags else inherited


def _missing_biome_rules(project: Project, document: dict[str, object]) -> list[str]:
    linter = table(document, "linter")
    if linter.get("enabled") is False:
        return ["linter.enabled"]
    rules = table(linter, "rules")
    recommended = rules.get("all") is True or rules.get("recommended") is not False
    missing = [] if recommended else ["recommended"]
    if not _group_active(rules.get("suspicious"), inherited=recommended, rule_name="noExplicitAny"):
        missing.append("noExplicitAny")
    if not react_declared(project):
        return missing
    if not _group_active(rules.get("correctness"), inherited=recommended, rule_name="useExhaustiveDependencies"):
        missing.append("useExhaustiveDependencies")
    if not _group_active(rules.get("a11y"), inherited=recommended):
        missing.append("a11y")
    return missing


def _has_broad_biome_ignore(document: dict[str, object]) -> bool:
    ignores = (*string_list(table(document, "files"), "ignore"), *string_list(table(document, "linter"), "ignore"))
    includes = string_list(table(document, "files"), "includes")
    negated = [p[1:] for p in includes if p.startswith("!")]
    return any(p.strip().rstrip("/") in BROAD_BIOME_IGNORES for p in (*ignores, *negated))


def biome_shortfall(project: Project) -> list[Finding]:
    if not _biome_configured(project):
        return []
    path = next((name for name in BIOME_CONFIGS if name in project.entries), None)
    if path is None:
        message = f"Biome has no biome.json or biome.jsonc enabling the required rule sets; {BIOME_FIX}"
        return [Finding(project.shown("package.json"), 1, CHECK_ID, Severity.ERROR, message)]
    try:
        config = _load_biome_config(project, path, frozenset())
        missing = _missing_biome_rules(project, config)
    except UnverifiedConfigError as error:
        return [
            unverified_finding(
                project, error.path, f"cannot verify that the Biome rule sets are configured: {error.reason}"
            )
        ]
    findings: list[Finding] = []
    if _has_broad_biome_ignore(config):
        msg = "Biome ignores source directories broadly; remove broad source patterns from files/linter ignore"
        findings.append(Finding(project.shown(path), 1, CHECK_ID, Severity.ERROR, msg))
    if missing:
        message = f"Biome does not enable the required rule sets ({', '.join(missing)}); {BIOME_FIX}"
        findings.append(Finding(project.shown(path), 1, CHECK_ID, Severity.ERROR, message))
    return findings
