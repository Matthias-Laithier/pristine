import re
from collections import defaultdict
from collections.abc import Iterator
from pathlib import PurePosixPath

from pristine.checks.definitions import PathCheck
from pristine.files.path_roles import is_test_path
from pristine.imports.repository import repository_import_graph
from pristine.reports.findings import Finding, Severity

CHECK_ID = "DEP-13"
ELIGIBLE_SUFFIXES = frozenset({".py", ".ts", ".tsx", ".js", ".jsx"})
EXEMPT_STEMS = frozenset({"constants", "contracts", "endpoints", "keys"})
DECLARATION_SUFFIX = ".d.ts"
MIN_DUPLICATE_FILES = 2
MIN_LITERAL_LENGTH = 4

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
QUERY_KEY_RE = re.compile(r"""\bqueryKey\s*:\s*\[\s*(['"])([^'"\n]{4,})\1""")
EVENT_TOPIC_RE = re.compile(r"""\b(?:emit|publish|subscribe)\s*\(\s*(['"])([a-z][a-z0-9_.:-]{3,})\1""")
PYTHON_PREFILTER = ("/api/", "/v", "emit(", "publish(", "subscribe(")
SCRIPT_PREFILTER = (*PYTHON_PREFILTER, "localStorage", "sessionStorage", "queryKey")
PYTHON_PATTERNS = (("route", API_PATH_RE), ("event", EVENT_TOPIC_RE))
SCRIPT_PATTERNS = (
    ("storage", STORAGE_RE),
    ("route", API_PATH_RE),
    ("queryKey", QUERY_KEY_RE),
    ("event", EVENT_TOPIC_RE),
)


def _strip_comments(text: str, *, is_python: bool) -> str:
    pattern = PY_COMMENT_OR_STR if is_python else JS_COMMENT_OR_STR

    def _replace(match: re.Match[str]) -> str:
        comment = match.group(1)
        return "\n" * comment.count("\n") if isinstance(comment, str) else match.group(0)

    return pattern.sub(_replace, text)


def _is_eligible(path: str) -> bool:
    pure = PurePosixPath(path)
    if pure.suffix.lower() not in ELIGIBLE_SUFFIXES or path.lower().endswith(DECLARATION_SUFFIX):
        return False
    return not is_test_path(pure) and pure.stem.lower() not in EXEMPT_STEMS


def _pattern_hits(cleaned: str, pattern: re.Pattern[str]) -> Iterator[tuple[str, int]]:
    line = 1
    last_pos = 0
    for match in pattern.finditer(cleaned):
        start = match.start()
        line += cleaned.count("\n", last_pos, start)
        last_pos = start
        value = match.group(2)
        if isinstance(value, str) and len(value) >= MIN_LITERAL_LENGTH:
            yield value, line


def _extract_literals(text: str, *, is_python: bool) -> dict[tuple[str, str], int]:
    tokens = PYTHON_PREFILTER if is_python else SCRIPT_PREFILTER
    if not any(tok in text for tok in tokens):
        return {}
    cleaned = _strip_comments(text, is_python=is_python)
    patterns = PYTHON_PATTERNS if is_python else SCRIPT_PATTERNS
    found: dict[tuple[str, str], int] = {}
    for kind, pattern in patterns:
        for value, line in _pattern_hits(cleaned, pattern):
            key = (kind, value)
            found[key] = min(found.get(key, line), line)
    return found


def check_contract_strings(paths: list[str]) -> list[Finding]:
    checked = set(paths)
    sources, _ = repository_import_graph(paths)
    occurrences: dict[tuple[str, str, str], dict[str, int]] = defaultdict(dict)
    for path, source in sorted(sources.items()):
        if not _is_eligible(path):
            continue
        is_python = path.endswith(".py")
        family = "python" if is_python else "script"
        for (kind, value), line in _extract_literals(source.text, is_python=is_python).items():
            occurrences[(family, kind, value)][path] = line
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
    check_id=CHECK_ID,
    title="Scattered Contract Strings",
    summary=(
        "Hardcoded contract string literals (length >= 4) duplicated across 2+ non-test files in web storage "
        "keys, /api/ or /vN/ route/fetch paths, TanStack queryKey arrays, and emit/publish/subscribe event "
        "topics. Pure constants/contracts/endpoints/keys modules and tests are exempt."
    ),
    run=check_contract_strings,
)
