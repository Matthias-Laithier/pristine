import posixpath
from fnmatch import fnmatchcase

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
)

TYPESCRIPT_CONFIG = "tsconfig.json"
LOCAL_PREFIXES = ("./", "../")
JSON_SUFFIX = ".json"
EXTENDS = "extends"
STRICT_OPTION = "strict"
UNCHECKED_INDEX_OPTION = "noUncheckedIndexedAccess"
VERBATIM_MODULE_OPTION = "verbatimModuleSyntax"
ISOLATED_MODULES_OPTION = "isolatedModules"
VITE_PACKAGE = "vite"
VITE_CONFIG_PATTERN = "vite.config.*"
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


def local_extension(origin: str, name: str) -> str:
    if not name.startswith(LOCAL_PREFIXES):
        raise UnverifiedConfigError(origin, f"{origin} {EXTENDS} {name}, which is not a local file")
    return name


def located(project: Project, origin: str, name: str) -> str:
    target = posixpath.normpath(posixpath.join(posixpath.dirname(origin), name))
    candidates = (target, f"{target}{JSON_SUFFIX}", posixpath.join(target, TYPESCRIPT_CONFIG))
    found = next((candidate for candidate in candidates if project.reader.is_local_file(candidate)), None)
    if found is None:
        raise UnverifiedConfigError(origin, f"{origin} refers to {name}, which is not a file of the repository")
    return found


def extended_names(document: dict[str, object]) -> list[str]:
    extends = document.get(EXTENDS)
    names = [extends] if isinstance(extends, str) else array(document, EXTENDS)
    return [name for name in names if isinstance(name, str)]


def compiler_option(project: Project, path: str, option: str, visited: frozenset[str]) -> bool | None:
    if path in visited:
        raise UnverifiedConfigError(path, f"the {EXTENDS} chain of {path} is circular")
    document = read_json_config(project, path)
    value = table(document, "compilerOptions").get(option)
    if isinstance(value, bool):
        return value
    bases = (located(project, path, local_extension(path, name)) for name in reversed(extended_names(document)))
    settings = (compiler_option(project, base, option, visited | {path}) for base in bases)
    return next((setting for setting in settings if setting is not None), None)


def strict_setting(project: Project, path: str, visited: frozenset[str]) -> bool | None:
    return compiler_option(project, path, STRICT_OPTION, visited)


def checked_configs(project: Project) -> list[str]:
    document = read_json_config(project, TYPESCRIPT_CONFIG)
    paths = [reference.get("path") for reference in array(document, "references") if isinstance(reference, dict)]
    names = [path for path in paths if isinstance(path, str)]
    if document.get("files") != [] or "include" in document or not names:
        return [TYPESCRIPT_CONFIG]
    return [located(project, TYPESCRIPT_CONFIG, name) for name in names]


def typescript_shortfall(project: Project, calls: Arguments) -> Shortfall | None:
    if passes_strict_flag(calls) or TYPESCRIPT_CONFIG not in project.entries:
        return None
    lax = (path for path in checked_configs(project) if strict_setting(project, path, frozenset()) is not True)
    return next((Shortfall(path, TYPESCRIPT_FIX) for path in lax), None)


def is_vite_project(project: Project) -> bool:
    manifest = project.root_manifest(Ecosystem.JAVASCRIPT)
    has_dependency = manifest is not None and VITE_PACKAGE in manifest.dependencies
    return has_dependency or any(fnmatchcase(entry, VITE_CONFIG_PATTERN) for entry in project.entries)


def _safe_compiler_option(project: Project, path: str, option: str) -> bool | None:
    try:
        return compiler_option(project, path, option, frozenset())
    except UnverifiedConfigError:
        return None


def config_advisories(project: Project, path: str, *, vite: bool) -> list[tuple[str, str]]:
    if _safe_compiler_option(project, path, STRICT_OPTION) is not True:
        return []
    advisories: list[tuple[str, str]] = []
    if _safe_compiler_option(project, path, UNCHECKED_INDEX_OPTION) is False:
        advisories.append((path, UNCHECKED_INDEX_WARNING))
    verbatim = _safe_compiler_option(project, path, VERBATIM_MODULE_OPTION)
    isolated = _safe_compiler_option(project, path, ISOLATED_MODULES_OPTION)
    if vite and verbatim is False and isolated is False:
        advisories.append((path, VITE_MODULE_WARNING))
    elif verbatim is False:
        advisories.append((path, VERBATIM_MODULE_WARNING))
    return advisories


def typescript_advisories(project: Project) -> list[tuple[str, str]]:
    if TYPESCRIPT_CONFIG not in project.entries:
        return []
    vite = is_vite_project(project)
    try:
        configs = checked_configs(project)
    except UnverifiedConfigError:
        return []
    advisories: list[tuple[str, str]] = []
    for path in configs:
        try:
            advisories.extend(config_advisories(project, path, vite=vite))
        except UnverifiedConfigError:
            continue
    return advisories


TYPESCRIPT = Probe("TypeScript", typescript_shortfall)
TYPESCRIPT_PROBES = {"tsc": TYPESCRIPT, "vue-tsc": TYPESCRIPT, "tsgo": TYPESCRIPT}
