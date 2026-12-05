import os
import re
from collections import defaultdict
from collections.abc import Iterator
from pathlib import PurePosixPath

from pristine.checks.definitions import PathCheck
from pristine.files.path_roles import PYTEST_CONFTEST, TEST_FILE_NAME, holds_test_material, is_test_path
from pristine.imports.edges import SourceFile
from pristine.imports.import_cache import ImportCache, read_with_stat
from pristine.imports.repository import repository_import_graph
from pristine.reports.findings import Finding, Severity
from pristine.services.outcome_cache import current_cache_session

CHECK_ID, CACHE_NAME = "DEP-13", "contract-strings-v1"
ELIGIBLE_SUFFIXES = frozenset({".py", ".ts", ".tsx", ".js", ".jsx"})
EXEMPT_STEMS = frozenset({"constants", "contracts", "endpoints", "keys"})
DECLARATION_SUFFIX = ".d.ts"
MIN_DUPLICATE_FILES, MIN_LITERAL_LENGTH, HIT_FIELDS = 2, 4, 3

PY_COMMENT_OR_STR = re.compile(
    r'"""[\s\S]*?"""|\'\'\'[\s\S]*?\'\'\'|"(?:\\.|[^"\\\n])*"|\'(?:\\.|[^\'\\\n])*\'|(#[^\n]*)'
)
JS_COMMENT_OR_STR = re.compile(
    r'"(?:\\.|[^"\\\n])*"|\'(?:\\.|[^\'\\\n])*\'|`(?:\\.|[^`\\])*`|(//[^\n]*|/\*[\s\S]*?\*/)'
)
STORAGE_RE = re.compile(
    r"""\b(?:localStorage|sessionStorage)\s*\.\s*(?:getItem|setItem|removeItem)\s*\(\s*(['"])([^'"\n]{4,})\1"""
)
API_PATH_RE = re.compile(
    r"""(?:@[\w.]+\.(?:get|post|put|patch|delete)|\bfetch)\s*\(\s*(['"`])(/(?:api|v\d+)/[A-Za-z0-9_/{}-]+)\1"""
)
API_VERSION_RE = re.compile(r"/v\d+/")
QUERY_KEY_RE = re.compile(r"""\bqueryKey\s*:\s*\[\s*(['"])([^'"\n]{4,})\1""")
EVENT_TOPIC_RE = re.compile(r"""\b(?:emit|publish|subscribe)\s*\(\s*(['"])([a-z][a-z0-9_.:-]{3,})\1""")

type LiteralHit = tuple[str, str, int]


def _is_eligible(path: str, dcache: dict[str, bool]) -> bool:
    slash, dot = path.rfind("/"), path.rfind(".")
    if dot <= slash or path[dot:].lower() not in ELIGIBLE_SUFFIXES or path.lower().endswith(DECLARATION_SUFFIX):
        return False
    if path[slash + 1 : dot].lower() in EXEMPT_STEMS:
        return False
    if "//" in path or path.endswith("/"):
        return not is_test_path(PurePosixPath(path))
    name = path[slash + 1 :]
    if name == PYTEST_CONFTEST or (("test" in name or ".spec." in name) and TEST_FILE_NAME.fullmatch(name) is not None):
        return False
    if slash <= 0:
        return True
    parent = path[:slash]
    if parent not in dcache:
        dcache[parent] = any(holds_test_material(p) for p in parent.split("/") if p != ".")
    return not dcache[parent]


def _strip_comments(text: str, *, is_python: bool) -> str:
    if is_python:
        return (
            PY_COMMENT_OR_STR.sub(lambda m: "" if m.group(1) is not None else m.group(0), text) if "#" in text else text
        )
    if "//" not in text and "/*" not in text:
        return text
    return JS_COMMENT_OR_STR.sub(
        lambda m: m.group(0) if (c := m.group(1)) is None else ("\n" * c.count("\n") if "\n" in c else ""), text
    )


def _pattern_hits(cleaned: str, pattern: re.Pattern[str]) -> Iterator[tuple[str, int]]:
    line, last_pos = 1, 0
    for match in pattern.finditer(cleaned):
        start = match.start()
        line += cleaned.count("\n", last_pos, start)
        last_pos = start
        value = match.group(2)
        if isinstance(value, str) and len(value) >= MIN_LITERAL_LENGTH:
            yield value, line


def _active_patterns(text: str, *, is_python: bool) -> list[tuple[str, re.Pattern[str]]]:
    active: list[tuple[str, re.Pattern[str]]] = []
    if not is_python and ("localStorage" in text or "sessionStorage" in text):
        active.append(("storage", STORAGE_RE))
    if ("@" in text or "fetch" in text) and (
        "/api/" in text or ("/v" in text and API_VERSION_RE.search(text) is not None)
    ):
        active.append(("route", API_PATH_RE))
    if not is_python and "queryKey" in text:
        active.append(("queryKey", QUERY_KEY_RE))
    if "emit" in text or "publish" in text or "subscribe" in text:
        active.append(("event", EVENT_TOPIC_RE))
    return active


def _extract_literals(text: str, *, is_python: bool) -> list[LiteralHit]:
    patterns = _active_patterns(text, is_python=is_python)
    if not patterns:
        return []
    cleaned = _strip_comments(text, is_python=is_python)
    found: dict[tuple[str, str], int] = {}
    for kind, pattern in patterns:
        for value, line in _pattern_hits(cleaned, pattern):
            key = (kind, value)
            found[key] = min(found.get(key, line), line)
    return [(kind, value, line) for (kind, value), line in found.items()]


def _decode_hits(raw: object) -> list[LiteralHit] | None:
    if not isinstance(raw, list):
        return None
    out: list[LiteralHit] = [
        (kind, value, line)
        for item in raw
        if isinstance(item, list)
        and len(item) == HIT_FIELDS
        and type(kind := item[0]) is str
        and type(value := item[1]) is str
        and type(line := item[2]) is int
    ]
    return out if len(out) == len(raw) else None


def _file_hits(path: str, source: SourceFile, cache: ImportCache | None, *, is_python: bool) -> list[LiteralHit]:
    if cache is None:
        return _extract_literals(source.text, is_python=is_python)
    hit, sig = cache.lookup(path, _decode_hits)
    if hit is not None:
        return [] if hit[0] else hit[1]
    loaded = read_with_stat(path)
    hits = _extract_literals(source.text if loaded is None else loaded[0], is_python=is_python)
    if loaded is not None:
        cache.record(path, sig, loaded[1], generated=not hits, encoded=[[k, v, ln] for k, v, ln in hits])
    return hits


def _collect_occurrences(
    sources: dict[str, SourceFile], checked: set[str], dir_tests: dict[str, bool], cache: ImportCache | None
) -> dict[tuple[str, str, str], dict[str, int]]:
    occurrences: dict[tuple[str, str, str], dict[str, int]] = defaultdict(dict)
    for path in checked:
        if (src := sources.get(path)) is None:
            continue
        is_py = path.endswith(".py")
        family = "python" if is_py else "script"
        for kind, value, line in _file_hits(path, src, cache, is_python=is_py):
            occurrences[(family, kind, value)][path] = line
    if not occurrences:
        return occurrences
    for path, src in sources.items():
        if path in checked or not _is_eligible(path, dir_tests):
            continue
        is_py = path.endswith(".py")
        family = "python" if is_py else "script"
        for kind, value, line in _file_hits(path, src, cache, is_python=is_py):
            occurrences[(family, kind, value)][path] = line
    return occurrences


def check_contract_strings(paths: list[str]) -> list[Finding]:
    dir_tests: dict[str, bool] = {}
    if not (checked := {path for path in paths if _is_eligible(path, dir_tests)}):
        return []
    sources, _ = repository_import_graph(paths)
    session = current_cache_session()
    opened = (
        session.open_data_store(CACHE_NAME)
        if session is not None and os.path.realpath(os.getcwd()) == os.path.realpath(session.cwd)
        else None
    )
    cache = None if opened is None else ImportCache(*opened)
    occurrences = _collect_occurrences(sources, checked, dir_tests, cache)
    if cache is not None:
        cache.save()
    findings = [
        Finding(
            path,
            line,
            CHECK_ID,
            Severity.WARNING,
            f"contract literal '{value}' is hardcoded in {len(by_file)} files; "
            "define once in a shared contract module and import it",
        )
        for (_, _, value), by_file in sorted(occurrences.items())
        if len(by_file) >= MIN_DUPLICATE_FILES
        for path, line in sorted(by_file.items())
        if path in checked
    ]
    return sorted(findings, key=lambda f: (f.path, f.line, f.message))


CHECK = PathCheck(
    CHECK_ID,
    "Scattered Contract Strings",
    "Hardcoded contract string literals (length >= 4) duplicated across 2+ non-test files in web storage "
    "keys, /api/ or /vN/ route/fetch paths, TanStack queryKey arrays, and emit/publish/subscribe event "
    "topics. Pure constants/contracts/endpoints/keys modules and tests are exempt.",
    check_contract_strings,
)
