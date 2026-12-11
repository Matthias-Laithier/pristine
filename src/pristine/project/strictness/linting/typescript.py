from pristine.project.automation import CHECK_ID, is_configured, is_typescript
from pristine.project.repository.loading import Project
from pristine.project.repository.manifests import table
from pristine.project.repository.tools import TOOLS_BY_NAME
from pristine.project.strictness.linting.eslint_configurations import (
    PACKAGE_CONFIG,
    SUPPORTED_FLAT_CONFIGS,
    package_config,
    resolve_config,
)
from pristine.project.strictness.linting.eslint_flat.parser import parse_flat_config
from pristine.project.strictness.strictness import (
    UnverifiedConfigError,
    read_json_config,
    string_list,
    unverified_finding,
)
from pristine.reports.findings import Finding, Severity

ESLINT = TOOLS_BY_NAME["eslint"]
STRICT_PRESET_NAME = "@typescript-eslint/strict-type-checked"
STRICT_PRESETS = frozenset({STRICT_PRESET_NAME, f"plugin:{STRICT_PRESET_NAME}"})
REACT_HOOKS_PRESET = frozenset({"plugin:react-hooks/recommended"})
JSX_A11Y_PRESETS = frozenset({"plugin:jsx-a11y/recommended", "plugin:jsx-a11y/strict"})
REACT_HOOKS_RULES = ("react-hooks/rules-of-hooks", "react-hooks/exhaustive-deps")
JSX_A11Y_RULE = "jsx-a11y/alt-text"
CORE_PRESET_RULES = ("@typescript-eslint/no-floating-promises", "@typescript-eslint/no-explicit-any")
BASE_PRESET_RULES = (*CORE_PRESET_RULES, "@typescript-eslint/no-misused-promises")
REQUIRED_EXPLICIT_RULES = ("@typescript-eslint/switch-exhaustiveness-check",)
ESLINT_FIX = (
    "enable @typescript-eslint/strict-type-checked, no-floating-promises, no-explicit-any, "
    "no-misused-promises, and switch-exhaustiveness-check (plus react-hooks and jsx-a11y in React projects)"
)
UNUSED_DISABLE_WARNING = (
    'ESLint explicitly disables "reportUnusedDisableDirectives"; remove the override or set it to "warn" or "error"'
)
DIRECTIVE_OPTION = "reportUnusedDisableDirectives"
UNPROVED_PRESET = "the explicit rules do not prove the @typescript-eslint/strict-type-checked preset"
UNKNOWN_EXTENDS = "the extends configuration does not include a supported strict preset"
ENABLED_SEVERITIES = ("error", "warn", 1, 2)
UNVERIFIED_PREFIX = "cannot verify that the ESLint rule sets are configured:"


def eslint_configured(project: Project) -> bool:
    manifest = project.root_manifest(ESLINT.ecosystem)
    return (
        manifest is not None
        and is_typescript(project, project.manifests[ESLINT.ecosystem])
        and is_configured(ESLINT, [manifest], project.entries)
    )


def rule_enabled(severity: object) -> bool:
    level = severity[0] if isinstance(severity, list) and severity else severity
    return not isinstance(level, bool) and level in ENABLED_SEVERITIES


def has_preset(extends: list[str], presets: frozenset[str]) -> bool:
    return not presets.isdisjoint(extends)


def react_declared(project: Project) -> bool:
    manifest = project.root_manifest(ESLINT.ecosystem)
    return manifest is not None and not manifest.dependencies.isdisjoint(("react", "react-dom"))


def base_shortfall(extends: list[str], rules: dict[str, object]) -> tuple[list[str], str]:
    if has_preset(extends, STRICT_PRESETS):
        disabled = [rule for rule in BASE_PRESET_RULES if rule in rules and not rule_enabled(rules[rule])]
        missing_explicit = [
            rule for rule in REQUIRED_EXPLICIT_RULES if rule not in rules or not rule_enabled(rules[rule])
        ]
        return [*disabled, *missing_explicit], ""
    if extends:
        return [], UNKNOWN_EXTENDS
    if all(rule in rules and rule_enabled(rules[rule]) for rule in CORE_PRESET_RULES):
        return [], UNPROVED_PRESET
    return [STRICT_PRESET_NAME], ""


def _is_disabled_directive(value: object) -> bool:
    return value is False or value == "off" or (not isinstance(value, bool) and value == 0)


def _unused_disable_findings(project: Project, path: str, document: dict[str, object]) -> list[Finding]:
    values = (document.get(DIRECTIVE_OPTION), table(document, "linterOptions").get(DIRECTIVE_OPTION))
    if any(_is_disabled_directive(value) for value in values):
        return [Finding(project.shown(path), 1, CHECK_ID, Severity.WARNING, UNUSED_DISABLE_WARNING)]
    return []


def react_shortfall(project: Project, extends: list[str], rules: dict[str, object]) -> list[str]:
    if not react_declared(project):
        return []
    missing: list[str] = []
    if not has_preset(extends, REACT_HOOKS_PRESET) or any(
        rule in rules and not rule_enabled(rules[rule]) for rule in REACT_HOOKS_RULES
    ):
        missing.append("react-hooks")
    if not has_preset(extends, JSX_A11Y_PRESETS) or (JSX_A11Y_RULE in rules and not rule_enabled(rules[JSX_A11Y_RULE])):
        missing.append("jsx-a11y")
    return missing


def load_eslint_document(project: Project, path: str) -> dict[str, object]:
    if path == PACKAGE_CONFIG:
        return package_config(project.root_manifest(ESLINT.ecosystem))
    if path in SUPPORTED_FLAT_CONFIGS:
        return parse_flat_config(project, path)
    return read_json_config(project, path)


def eslint_shortfall(project: Project) -> list[Finding]:
    if not eslint_configured(project):
        return []
    path, limitation = resolve_config(project, project.manifests[ESLINT.ecosystem])
    if limitation is not None:
        return [unverified_finding(project, path, f"{UNVERIFIED_PREFIX} {path} {limitation}")]
    try:
        document = load_eslint_document(project, path)
        extends, rules = string_list(document, "extends"), table(document, "rules")
        missing, reason = base_shortfall(extends, rules)
        if not reason:
            missing.extend(react_shortfall(project, extends, rules))
    except UnverifiedConfigError as error:
        return [unverified_finding(project, error.path, f"{UNVERIFIED_PREFIX} {error.reason}")]
    findings = _unused_disable_findings(project, path, document)
    if not missing and reason:
        return [unverified_finding(project, path, f"{UNVERIFIED_PREFIX} {reason}"), *findings]
    if not missing:
        return findings
    message = f"ESLint does not enable the required rule sets ({', '.join(missing)}); {ESLINT_FIX}"
    return [Finding(project.shown(path), 1, CHECK_ID, Severity.ERROR, message), *findings]
