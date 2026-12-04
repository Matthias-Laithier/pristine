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
UNCHECKED_INDEX_WARNING = (
    'TypeScript explicitly disables "noUncheckedIndexedAccess"; '
    'remove "noUncheckedIndexedAccess": false or set it to true in compilerOptions'
)
VERBATIM_MODULE_WARNING = (
    'TypeScript explicitly disables "verbatimModuleSyntax"; '
    'remove "verbatimModuleSyntax": false or set it to true in compilerOptions'
)
VITE_MODULE_WARNING = (
    'Vite TypeScript project explicitly disables both "verbatimModuleSyntax" and "isolatedModules"; '
    'enable "verbatimModuleSyntax": true in compilerOptions'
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


def typescript_shortfall(project: Project, calls: Arguments) -> Shortfall | None:
    if passes_strict_flag(calls) or TYPESCRIPT_CONFIG not in project.entries:
        return None
    lax = (
        path for path in checked_configs(project) if compiler_option(project, path, "strict", frozenset()) is not True
    )
    return next((Shortfall(path, TYPESCRIPT_FIX) for path in lax), None)


def _is_vite_project(project: Project) -> bool:
    manifest = project.root_manifest(Ecosystem.JAVASCRIPT)
    if manifest is not None and "vite" in manifest.dependencies:
        return True
    return any(entry.startswith("vite.config.") for entry in project.entries)


def _safe_compiler_option(project: Project, path: str, option: str) -> bool | None:
    try:
        return compiler_option(project, path, option, frozenset())
    except UnverifiedConfigError:
        return None


def _config_advisories(project: Project, path: str, *, vite: bool) -> list[tuple[str, str]]:
    if _safe_compiler_option(project, path, "strict") is not True:
        return []
    advisories: list[tuple[str, str]] = []
    if _safe_compiler_option(project, path, "noUncheckedIndexedAccess") is False:
        advisories.append((path, UNCHECKED_INDEX_WARNING))
    verbatim = _safe_compiler_option(project, path, "verbatimModuleSyntax")
    if vite and verbatim is False and _safe_compiler_option(project, path, "isolatedModules") is False:
        advisories.append((path, VITE_MODULE_WARNING))
    elif verbatim is False:
        advisories.append((path, VERBATIM_MODULE_WARNING))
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
