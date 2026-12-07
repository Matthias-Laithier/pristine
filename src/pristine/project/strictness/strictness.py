import posixpath
from collections.abc import Callable
from dataclasses import dataclass

from pristine.project.repository.loading import Project
from pristine.project.strictness.jsonc import parse_jsonc
from pristine.reports.findings import Finding, FindingKind, Severity

CHECK_ID = "PROJ-3"

type Arguments = list[list[str]]


@dataclass(frozen=True)
class Shortfall:
    path: str
    fix: str


type StrictnessCheck = Callable[[Project, Arguments], Shortfall | None]


@dataclass(frozen=True)
class Probe:
    subject: str
    check: StrictnessCheck


@dataclass(frozen=True)
class _CachedJson:
    document: dict[str, object]


class UnverifiedConfigError(Exception):
    def __init__(self, path: str, reason: str) -> None:
        super().__init__(f"{path}: {reason}")
        self.path = path
        self.reason = reason


def passes_strict_flag(calls: Arguments) -> bool:
    return any("--strict" in arguments for arguments in calls)


def read_json_config(project: Project, path: str) -> dict[str, object]:
    key = f"json:{path}"
    cached = project.cache.get(key)
    if isinstance(cached, _CachedJson):
        return cached.document
    text = project.reader.text(path)
    if text is None:
        raise UnverifiedConfigError(path, f"{path} is unreadable")
    try:
        document = parse_jsonc(text)
    except ValueError as error:
        raise UnverifiedConfigError(path, f"{path} is not valid JSON with comments ({error})") from error
    if not isinstance(document, dict):
        raise UnverifiedConfigError(path, f"the top level of {path} is not a JSON object")
    result = dict[str, object](document)
    project.cache[key] = _CachedJson(result)
    return result


def string_list(document: dict[str, object], key: str) -> list[str]:
    value = document.get(key)
    if isinstance(value, str):
        return [value]
    return [item for item in value if isinstance(item, str)] if isinstance(value, list) else []


def resolve_local_relative(project: Project, origin: str, reference: str, suffixes: tuple[str, ...] = ("",)) -> str:
    target = posixpath.normpath(posixpath.join(posixpath.dirname(origin), reference))
    candidates = (posixpath.normpath(f"{target}{suffix}") for suffix in suffixes)
    found = next((candidate for candidate in candidates if project.reader.is_local_file(candidate)), None)
    if found is None:
        raise UnverifiedConfigError(origin, f"{origin} refers to {reference}, which is not a file of the repository")
    return found


def unverified_finding(project: Project, path: str, message: str) -> Finding:
    return Finding(project.shown(path), 1, CHECK_ID, Severity.WARNING, message, FindingKind.VERIFICATION)
