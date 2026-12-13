import configparser
from dataclasses import dataclass

from pristine.project.repository.loading import Project
from pristine.project.repository.manifests import table
from pristine.project.repository.tools import Ecosystem
from pristine.project.strictness.strictness import (
    Arguments,
    Probe,
    Shortfall,
    StrictnessCheck,
    UnverifiedConfigError,
    passes_strict_flag,
    read_json_config,
)

MYPY = "mypy"
MYPY_INI_FILES = ("mypy.ini", ".mypy.ini")
SETUP_CFG = "setup.cfg"
MYPY_FIX = "set strict = true in its configuration or pass --strict in make check"
PYRIGHT_CONFIG = "pyrightconfig.json"
MODE_KEY = "typeCheckingMode"
PYRIGHT_FIX = f'set {MODE_KEY} to "strict"'
PYRIGHT_CRITICAL_RULES = (
    "reportGeneralTypeIssues",
    "reportMissingImports",
    "reportOptionalMemberAccess",
    "reportOptionalSubscript",
)
TY_CRITICAL_RULES = ("unresolved-reference", "invalid-assignment", "invalid-return-type", "invalid-argument-type")
BROAD_EXCLUDES = frozenset({"*", "**", "src", "src/*", "src/**", "app", "app/*", "app/**"})


@dataclass(frozen=True)
class PyrightFlavor:
    sections: tuple[str, ...]
    strict_modes: frozenset[str]
    default_is_strict: bool


PYRIGHT = PyrightFlavor(("pyright",), frozenset({"strict"}), default_is_strict=False)
BASEDPYRIGHT = PyrightFlavor(
    ("basedpyright", "pyright"), frozenset({"strict", "recommended", "all"}), default_is_strict=True
)


def parse_mypy_ini(project: Project, path: str) -> configparser.ConfigParser:
    key = f"ini:{path}"
    cached = project.cache.get(key)
    if isinstance(cached, configparser.ConfigParser):
        return cached
    text = project.reader.text(path)
    if text is None:
        raise UnverifiedConfigError(path, f"{path} is unreadable")
    parser = configparser.ConfigParser(interpolation=None)
    try:
        parser.read_string(text)
    except configparser.Error as error:
        raise UnverifiedConfigError(path, f"{path} cannot be parsed ({error})") from error
    project.cache[key] = parser
    return parser


def ini_strict(project: Project, path: str) -> bool | None:
    parser = parse_mypy_ini(project, path)
    if not parser.has_section(MYPY):
        return None
    try:
        return parser.getboolean(MYPY, "strict", fallback=False)
    except ValueError as error:
        raise UnverifiedConfigError(path, f"{path} cannot be parsed ({error})") from error


def mypy_configuration(project: Project) -> tuple[str, bool]:
    if ini_file := next((name for name in MYPY_INI_FILES if name in project.entries), None):
        return ini_file, bool(ini_strict(project, ini_file))
    manifest = project.root_manifest(Ecosystem.PYTHON)
    if manifest and MYPY in manifest.settings:
        return manifest.path, table(manifest.settings, MYPY).get("strict") is True
    if SETUP_CFG in project.entries and (setup_strict := ini_strict(project, SETUP_CFG)) is not None:
        return SETUP_CFG, setup_strict
    return manifest.path if manifest else SETUP_CFG, False


def mypy_shortfall(project: Project, calls: Arguments) -> Shortfall | None:
    if passes_strict_flag(calls):
        return None
    path, strict = mypy_configuration(project)
    return None if strict else Shortfall(path, MYPY_FIX)


def _pyright_section(project: Project, flavor: PyrightFlavor) -> tuple[str, dict[str, object]]:
    if PYRIGHT_CONFIG in project.entries:
        return PYRIGHT_CONFIG, read_json_config(project, PYRIGHT_CONFIG)
    manifest = project.root_manifest(Ecosystem.PYTHON)
    settings = manifest.settings if manifest else {}
    section: dict[str, object] = next((table(settings, name) for name in flavor.sections if name in settings), {})
    return (manifest.path if manifest else PYRIGHT_CONFIG), section


def _has_broad_exclude(section: dict[str, object]) -> bool:
    raw = section.get("exclude")
    return isinstance(raw, list) and any(isinstance(p, str) and p.strip().rstrip("/") in BROAD_EXCLUDES for p in raw)


def pyright_check(flavor: PyrightFlavor) -> StrictnessCheck:
    def check(project: Project, _: Arguments) -> Shortfall | None:
        path, section = _pyright_section(project, flavor)
        mode = section.get(MODE_KEY)
        strict = isinstance(mode, str) and mode in flavor.strict_modes if mode is not None else flavor.default_is_strict
        if not strict:
            return Shortfall(path, PYRIGHT_FIX)
        disabled = [r for r in PYRIGHT_CRITICAL_RULES if section.get(r) in {"none", False}]
        if disabled:
            return Shortfall(path, f"do not disable critical Pyright rules ({', '.join(disabled)})")
        if _has_broad_exclude(section):
            return Shortfall(path, "do not exclude source directories from Pyright type checking")
        return None

    return check


def ty_shortfall(project: Project, _: Arguments) -> Shortfall | None:
    manifest = project.root_manifest(Ecosystem.PYTHON)
    if manifest is None:
        return None
    ty_table = table(manifest.settings, "ty")
    rules = table(ty_table, "rules")
    disabled = [r for r in TY_CRITICAL_RULES if rules.get(r) == "ignore"]
    if disabled:
        return Shortfall(manifest.path, f"do not set critical ty rules ({', '.join(disabled)}) to 'ignore'")
    src_table = table(ty_table, "src")
    if _has_broad_exclude(src_table):
        return Shortfall(manifest.path, "do not exclude source directories in [tool.ty.src]")
    return None


PYTHON_PROBES = {
    MYPY: Probe(MYPY, mypy_shortfall),
    "pyright": Probe("pyright", pyright_check(PYRIGHT)),
    "basedpyright": Probe("basedpyright", pyright_check(BASEDPYRIGHT)),
    "ty": Probe("ty", ty_shortfall),
}
