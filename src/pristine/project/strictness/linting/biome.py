import posixpath

from pristine.project.automation import CHECK_ID, is_configured, is_typescript
from pristine.project.repository.loading import Project
from pristine.project.repository.manifests import array, table
from pristine.project.repository.tools import TOOLS_BY_NAME
from pristine.project.strictness.linting.typescript import react_declared
from pristine.project.strictness.strictness import UnverifiedConfigError, read_json_config
from pristine.reports.findings import Finding, FindingKind, Severity

BIOME = TOOLS_BY_NAME["biome"]
BIOME_CONFIGS = ("biome.json", "biome.jsonc")
PACKAGE_MANIFEST = "package.json"
LOCAL_PREFIXES = ("./", "../")
ENABLED_LEVELS = frozenset({"error", "warn", "on"})
FIRST_LINE = 1
BIOME_FIX = (
    "enable linter.rules.recommended = true with noExplicitAny "
    "(plus useExhaustiveDependencies and a11y in React projects)"
)


def biome_configured(project: Project) -> bool:
    manifest = project.root_manifest(BIOME.ecosystem)
    if manifest is None or not is_typescript(project, project.manifests[BIOME.ecosystem]):
        return False
    return is_configured(BIOME, [manifest], project.entries)


def biome_config_path(project: Project) -> str | None:
    return next((name for name in BIOME_CONFIGS if name in project.entries), None)


def extended_paths(document: dict[str, object]) -> list[str]:
    value = document.get("extends")
    if isinstance(value, str):
        return [value]
    return [entry for entry in array(document, "extends") if isinstance(entry, str)]


def resolve_local_base(project: Project, origin: str, name: str) -> str:
    if not name.startswith(LOCAL_PREFIXES):
        raise UnverifiedConfigError(origin, f"{origin} extends {name}, which is not a local file")
    target = posixpath.normpath(posixpath.join(posixpath.dirname(origin), name))
    if not project.reader.is_local_file(target):
        raise UnverifiedConfigError(origin, f"{origin} refers to {name}, which is not a file of the repository")
    return target


def merge_tables(base: dict[str, object], child: dict[str, object]) -> dict[str, object]:
    merged = dict(base)
    for key, value in child.items():
        prior = merged.get(key)
        merged[key] = merge_tables(prior, value) if isinstance(prior, dict) and isinstance(value, dict) else value
    return merged


def load_biome_config(project: Project, path: str, visited: frozenset[str]) -> dict[str, object]:
    if path in visited:
        raise UnverifiedConfigError(path, f"the extends chain of {path} is circular")
    document = read_json_config(project, path)
    merged: dict[str, object] = {}
    for name in extended_paths(document):
        target = resolve_local_base(project, path, name)
        merged = merge_tables(merged, load_biome_config(project, target, visited | {path}))
    return merge_tables(merged, document)


def biome_rule_enabled(value: object) -> bool:
    if isinstance(value, str):
        return value in ENABLED_LEVELS
    if isinstance(value, dict):
        level = value.get("level")
        return isinstance(level, str) and level in ENABLED_LEVELS
    return False


def group_flag(group: dict[str, object]) -> bool | None:
    flags = [value for key in ("all", "recommended") if isinstance(value := group.get(key), bool)]
    return any(flags) if flags else None


def rule_active(group_value: object, rule_name: str, *, inherited: bool) -> bool:
    if group_value == "off":
        return False
    if group_value == "on":
        return True
    if not isinstance(group_value, dict):
        return inherited
    if rule_name in group_value:
        return biome_rule_enabled(group_value[rule_name])
    flag = group_flag(group_value)
    return inherited if flag is None else flag


def group_active(group_value: object, *, inherited: bool) -> bool:
    if isinstance(group_value, str) and group_value in {"off", "on"}:
        return group_value == "on"
    if not isinstance(group_value, dict):
        return inherited
    flag = group_flag(group_value)
    return inherited if flag is None else flag


def missing_biome_rules(project: Project, document: dict[str, object]) -> list[str]:
    linter = table(document, "linter")
    if linter.get("enabled") is False:
        return ["linter.enabled"]
    rules = table(linter, "rules")
    recommended = rules.get("all") is True or rules.get("recommended") is not False
    missing = [] if recommended else ["recommended"]
    if not rule_active(rules.get("suspicious"), "noExplicitAny", inherited=recommended):
        missing.append("noExplicitAny")
    if not react_declared(project):
        return missing
    if not rule_active(rules.get("correctness"), "useExhaustiveDependencies", inherited=recommended):
        missing.append("useExhaustiveDependencies")
    if not group_active(rules.get("a11y"), inherited=recommended):
        missing.append("a11y")
    return missing


def biome_finding(project: Project, path: str, message: str, severity: Severity, kind: FindingKind) -> Finding:
    return Finding(project.shown(path), FIRST_LINE, CHECK_ID, severity, message, kind)


def biome_shortfall(project: Project) -> list[Finding]:
    if not biome_configured(project):
        return []
    path = biome_config_path(project)
    if path is None:
        message = f"Biome has no biome.json or biome.jsonc enabling the required rule sets; {BIOME_FIX}"
        return [biome_finding(project, PACKAGE_MANIFEST, message, Severity.ERROR, FindingKind.CODE)]
    try:
        document = load_biome_config(project, path, frozenset())
        missing = missing_biome_rules(project, document)
    except UnverifiedConfigError as error:
        message = f"cannot verify that the Biome rule sets are configured: {error.reason}"
        return [biome_finding(project, error.path, message, Severity.WARNING, FindingKind.VERIFICATION)]
    if not missing:
        return []
    message = f"Biome does not enable the required rule sets ({', '.join(missing)}); {BIOME_FIX}"
    return [biome_finding(project, path, message, Severity.ERROR, FindingKind.CODE)]
