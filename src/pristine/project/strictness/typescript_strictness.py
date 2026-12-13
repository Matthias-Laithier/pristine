from pristine.project.repository.loading import Project
from pristine.project.repository.manifests import array, table
from pristine.project.repository.tools import Ecosystem
from pristine.project.strictness.strictness import (
    Arguments,
    Probe,
    Shortfall,
    UnverifiedConfigError,
    passes_strict_flag,
    read_json_config,
    resolve_local_relative,
    string_list,
)

TYPESCRIPT_CONFIG = "tsconfig.json"
CONFIG_SUFFIXES = ("", ".json", f"/{TYPESCRIPT_CONFIG}")
TYPESCRIPT_FIX = 'set "strict": true in compilerOptions'
STRICT_SUBFLAGS = (
    "noImplicitAny",
    "strictNullChecks",
    "strictFunctionTypes",
    "strictBindCallApply",
    "strictPropertyInitialization",
    "noImplicitThis",
    "useUnknownInCatchVariables",
    "alwaysStrict",
)
UNCHECKED_INDEX_WARNING = (
    'TypeScript does not enable "noUncheckedIndexedAccess"; set "noUncheckedIndexedAccess": true in compilerOptions'
)
VERBATIM_MODULE_WARNING = (
    'TypeScript explicitly disables "verbatimModuleSyntax"; '
    'remove "verbatimModuleSyntax": false or set it to true in compilerOptions'
)
VITE_MODULE_WARNING = (
    'Vite TypeScript project explicitly disables both "verbatimModuleSyntax" and "isolatedModules"; '
    'enable "verbatimModuleSyntax": true in compilerOptions'
)
ERASABLE_SYNTAX_WARNING = (
    'TypeScript explicitly disables "erasableSyntaxOnly"; '
    'remove "erasableSyntaxOnly": false or set it to true in compilerOptions'
)
IMPLICIT_OVERRIDE_WARNING = (
    'TypeScript explicitly disables "noImplicitOverride"; '
    'remove "noImplicitOverride": false or set it to true in compilerOptions'
)
EXPLICIT_FALSE_ADVISORIES = (
    ("erasableSyntaxOnly", ERASABLE_SYNTAX_WARNING),
    ("noImplicitOverride", IMPLICIT_OVERRIDE_WARNING),
)


def _local_extension(origin: str, name: str) -> str:
    if not name.startswith(("./", "../")):
        raise UnverifiedConfigError(origin, f"{origin} extends {name}, which is not a local file")
    return name


def compiler_option(project: Project, path: str, option: str, visited: frozenset[str]) -> bool | None:
    if path in visited:
        raise UnverifiedConfigError(path, f"the extends chain of {path} is circular")
    document = read_json_config(project, path)
    value = table(document, "compilerOptions").get(option)
    if isinstance(value, bool):
        return value
    bases = (
        resolve_local_relative(project, path, _local_extension(path, name), CONFIG_SUFFIXES)
        for name in reversed(string_list(document, "extends"))
    )
    settings = (compiler_option(project, base, option, visited | {path}) for base in bases)
    return next((setting for setting in settings if setting is not None), None)


def checked_configs(project: Project) -> list[str]:
    document = read_json_config(project, TYPESCRIPT_CONFIG)
    names = [
        path
        for reference in array(document, "references")
        if isinstance(reference, dict) and isinstance(path := reference.get("path"), str)
    ]
    if document.get("files") != [] or "include" in document or not names:
        return [TYPESCRIPT_CONFIG]
    return [resolve_local_relative(project, TYPESCRIPT_CONFIG, name, CONFIG_SUFFIXES) for name in names]


def _config_shortfall(project: Project, path: str) -> Shortfall | None:
    if compiler_option(project, path, "strict", frozenset()) is not True:
        return Shortfall(path, TYPESCRIPT_FIX)
    disabled = [opt for opt in STRICT_SUBFLAGS if compiler_option(project, path, opt, frozenset()) is False]
    if disabled:
        joined = ", ".join(disabled)
        return Shortfall(path, f"remove explicit false overrides on strict sub-flags ({joined}) in compilerOptions")
    return None


def typescript_shortfall(project: Project, calls: Arguments) -> Shortfall | None:
    if passes_strict_flag(calls) or TYPESCRIPT_CONFIG not in project.entries:
        return None
    for path in checked_configs(project):
        if (shortfall := _config_shortfall(project, path)) is not None:
            return shortfall
    return None


def _is_vite_project(project: Project) -> bool:
    manifest = project.root_manifest(Ecosystem.JAVASCRIPT)
    if manifest is not None and "vite" in manifest.dependencies:
        return True
    return any(entry.startswith("vite.config.") for entry in project.entries)


def _safe_compiler_option(project: Project, path: str, option: str) -> tuple[bool | None, bool]:
    try:
        return compiler_option(project, path, option, frozenset()), True
    except UnverifiedConfigError:
        return None, False


def _config_advisories(project: Project, path: str, *, vite: bool) -> list[tuple[str, str]]:
    strict, _ = _safe_compiler_option(project, path, "strict")
    if strict is not True:
        return []
    advisories: list[tuple[str, str]] = []
    unchecked, verified = _safe_compiler_option(project, path, "noUncheckedIndexedAccess")
    if verified and unchecked is not True:
        advisories.append((path, UNCHECKED_INDEX_WARNING))
    verbatim, _ = _safe_compiler_option(project, path, "verbatimModuleSyntax")
    isolated, _ = _safe_compiler_option(project, path, "isolatedModules")
    if vite and verbatim is False and isolated is False:
        advisories.append((path, VITE_MODULE_WARNING))
    elif verbatim is False:
        advisories.append((path, VERBATIM_MODULE_WARNING))
    advisories.extend(
        (path, warning)
        for option, warning in EXPLICIT_FALSE_ADVISORIES
        if _safe_compiler_option(project, path, option)[0] is False
    )
    return advisories


def typescript_advisories(project: Project) -> list[tuple[str, str]]:
    if TYPESCRIPT_CONFIG not in project.entries:
        return []
    try:
        configs = checked_configs(project)
    except UnverifiedConfigError:
        return []
    vite = _is_vite_project(project)
    return [item for path in configs for item in _config_advisories(project, path, vite=vite)]


TYPESCRIPT = Probe("TypeScript", typescript_shortfall)
TYPESCRIPT_PROBES = {"tsc": TYPESCRIPT, "vue-tsc": TYPESCRIPT, "tsgo": TYPESCRIPT}
