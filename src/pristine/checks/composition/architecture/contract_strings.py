import re
from collections import defaultdict
from collections.abc import Iterator, Sequence
from functools import lru_cache
from pathlib import PurePosixPath

from pristine.checks.definitions import PathCheck
from pristine.files.path_roles import PYTEST_CONFTEST, TEST_FILE_NAME, holds_test_material, is_test_path
from pristine.imports.edges import SourceFile
from pristine.imports.import_cache import ImportCache, read_with_stat
from pristine.imports.repository.graph import repository_import_graph
from pristine.reports import outcomes
from pristine.reports.findings import Finding, Severity

CHECK_ID, CACHE_NAME = "DEP-13", "contract-strings-v1"
ELIGIBLE_SUFFIXES = frozenset({".py", ".ts", ".tsx", ".js", ".jsx"})
EXEMPT_STEMS = frozenset({"constants", "contracts", "endpoints", "keys"})
DECLARATION_SUFFIX = ".d.ts"
MIN_DUPLICATE_FILES, MIN_LITERAL_LENGTH = 2, 4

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


@lru_cache(maxsize=8192)
def _test_directory(directory: str) -> bool:
    return any(holds_test_material(p) for p in directory.split("/") if p != ".")


def _is_eligible(path: str) -> bool:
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
    return slash <= 0 or not _test_directory(path[:slash])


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


def _extract_literals(text: str, *, is_python: bool) -> list[outcomes.ContractHit]:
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


def worker_hits(path: str, text: str) -> tuple[outcomes.ContractHit, ...] | None:
    return tuple(_extract_literals(text, is_python=path.endswith(".py"))) if _is_eligible(path) else None


def _decode_hits(raw: object) -> list[outcomes.ContractHit] | None:
    try:
        return list(outcomes.decoded_contract_hits(raw))
    except outcomes.MalformedOutcomeLine:
        return None


def _file_hits(
    source: SourceFile, cache: ImportCache | None, outcome: outcomes.Outcome | None
) -> Sequence[outcomes.ContractHit]:
    path = source.path
    hits = outcome.contract_hits if isinstance(outcome, outcomes.Checked) else None
    signature = outcome.source_signature if isinstance(outcome, outcomes.Checked) else None
    if hits is not None and cache is not None and signature is not None:
        cache.record(path, signature, signature, generated=not hits, encoded=[list(row) for row in hits])
    if hits is not None:
        return hits
    is_python = path.endswith(".py")
    if cache is None:
        return _extract_literals(source.text, is_python=is_python)
    hit, sig = cache.lookup(path, _decode_hits)
    if hit is not None:
        return hit[1]
    loaded = read_with_stat(path)
    extracted = _extract_literals(source.text if loaded is None else loaded[0], is_python=is_python)
    if loaded is not None:
        cache.record(path, sig, loaded[1], generated=not extracted, encoded=[list(row) for row in extracted])
    return extracted


def _collect_occurrences(
    sources: dict[str, SourceFile], checked: set[str], cache: ImportCache | None, workers: dict[str, outcomes.Outcome]
) -> dict[tuple[str, str, str], dict[str, int]]:
    occurrences: dict[tuple[str, str, str], dict[str, int]] = defaultdict(dict)
    candidates = (src for path in checked if (src := sources.get(path)) is not None)
    for src in candidates:
        _add_occurrences(src, cache, workers.get(src.path), occurrences)
    if not occurrences:
        return occurrences
    for src in (src for path, src in sources.items() if path not in checked and _is_eligible(path)):
        _add_occurrences(src, cache, workers.get(src.path), occurrences)
    return occurrences


def _add_occurrences(
    source: SourceFile,
    cache: ImportCache | None,
    outcome: outcomes.Outcome | None,
    occurrences: dict[tuple[str, str, str], dict[str, int]],
) -> None:
    family = "python" if source.path.endswith(".py") else "script"
    for kind, value, line in _file_hits(source, cache, outcome):
        occurrences[(family, kind, value)][source.path] = line


def check_contract_strings(paths: list[str]) -> list[Finding]:
    if not (checked := {path for path in paths if _is_eligible(path)}):
        return []
    sources, _ = repository_import_graph(paths)
    occurrences = _collect_occurrences(
        sources, checked, cache := ImportCache.open(CACHE_NAME), outcomes.pending_worker_outcomes() or {}
    )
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
