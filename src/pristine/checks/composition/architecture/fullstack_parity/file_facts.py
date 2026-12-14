import os
import re
from collections.abc import Callable
from pathlib import PurePosixPath

from pristine.checks.composition.architecture.fullstack_parity.python_facts import (
    PyFacts,
    analyze_python,
    has_py_signal,
    norm_route,
)
from pristine.files.path_roles import TEST_FILE_NAME, holds_test_material, is_test_path
from pristine.imports.barrels import is_pure_barrel
from pristine.imports.edges import SourceFile
from pristine.imports.import_cache import (
    ImportCache,
    decode_script_specifiers,
    encode_script_specifiers,
    read_with_stat,
)
from pristine.imports.repository.session import parsed_ast, session_file_stats

CACHE_NAME = "fullstack-parity-v2"
type FileStats = dict[str, os.stat_result | None]
PYTHON_FACT_FIELDS = 7
SCRIPT_SUFFIXES = (".ts", ".tsx", ".js", ".jsx")
JS_NOISE = re.compile(r'"(?:\\.|[^"\\\n])*"|\'(?:\\.|[^\'\\\n])*\'|`(?:\\.|[^`\\])*`|(//[^\n]*|/\*[\s\S]*?\*/)')
FETCH_API_RE = re.compile(
    r"""\b(?:fetch|(?:axios|ky)\.(?:get|post|put|patch|delete|head|options|request))\s*(?:<[^>\n]+>\s*)?\(\s*"""
    r"""(?:(['"])(?P<lit>/api/[^'"?\s]+)(?:\?[^'"]*)?\1|"""
    r"""`(?P<tpl>/api/[A-Za-z0-9_-]+(?:/(?:[A-Za-z0-9_-]+|\$\{[^}]+\}))*)(?:\?[^`]*)?`)"""
)


def is_script(path: str) -> bool:
    return path.lower().endswith(SCRIPT_SUFFIXES) and not path.endswith(".d.ts") and _has_script_name(path)


def _has_script_name(path: str) -> bool:
    return "." in path.rsplit("/", 1)[-1].lstrip(".")


def open_cache() -> ImportCache | None:
    return ImportCache.open(CACHE_NAME)


def _file_facts[T](
    source: SourceFile,
    cache: ImportCache | None,
    extract: Callable[[str], list[T]],
    decode: Callable[[object], list[T] | None],
    encode: Callable[[list[T]], list[object]],
    stats: FileStats,
) -> list[T]:
    if cache is None:
        return extract(source.text)
    path = source.path
    hit, sig = cache.lookup(path, decode, stat_result=stats[path]) if path in stats else cache.lookup(path, decode)
    if hit is not None:
        return hit[1]
    loaded = read_with_stat(source.path)
    facts = extract(source.text if loaded is None else loaded[0])
    if loaded is not None:
        cache.record(source.path, sig, loaded[1], generated=not facts, encoded=encode(facts))
    return facts


def _extract_fetches(text: str) -> list[tuple[str, int]]:
    if "/api/" not in text or ("fetch" not in text and "axios" not in text and "ky." not in text):
        return []
    cleaned = (
        JS_NOISE.sub(lambda m: "\n" * m.group(1).count("\n") if isinstance(m.group(1), str) else m.group(0), text)
        if "//" in text or "/*" in text
        else text
    )
    return [
        (norm_route(raw), cleaned.count("\n", 0, m.start()) + 1)
        for m in FETCH_API_RE.finditer(cleaned)
        if isinstance(raw := m.group("lit") or m.group("tpl"), str)
    ]


def fetch_calls(source: SourceFile, cache: ImportCache | None, stats: FileStats) -> list[tuple[str, int]]:
    calls = _file_facts(source, cache, _extract_fetches, decode_script_specifiers, encode_script_specifiers, stats)
    return [] if calls and is_test_path(PurePosixPath(source.path)) else calls


def _rows(raw: object, *columns: type | tuple[type, ...]) -> bool:
    return isinstance(raw, list) and all(
        isinstance(row, list)
        and len(row) == len(columns)
        and all(isinstance(value, kind) for value, kind in zip(row, columns, strict=True))
        for row in raw
    )


def _decode_py(raw: object) -> list[PyFacts | None] | None:
    if raw == [None]:
        return [None]
    if not isinstance(raw, list) or len(raw) != PYTHON_FACT_FIELDS:
        return None
    barrel, routers, routes, has_include, mounts, imports, settings = raw
    if type(barrel) is not bool or type(has_include) is not bool:
        return None
    if not (_rows(routers, str, int, str) and _rows(routes, str, str, str, int) and _rows(mounts, str, str)):
        return None
    if not (_rows(imports, str, int, (str, type(None))) and _rows(settings, str, int, str)):
        return None
    facts = PyFacts(
        {key: (line, prefix) for key, line, prefix in routers},
        [(recv, method, path, line) for recv, method, path, line in routes],
        has_include,
        [(arg, prefix) for arg, prefix in mounts],
        {key: (line, symbol) for key, line, symbol in imports},
        {key: (line, name) for key, line, name in settings},
    )
    return [None, facts] if barrel else [facts]


def _encode_py(entries: list[PyFacts | None]) -> list[object]:
    facts = entries[-1] if entries else None
    if facts is None:
        return list(entries)
    return [
        entries[0] is None,
        [(name, *item) for name, item in facts.routers.items()],
        facts.routes,
        facts.has_include,
        facts.mounts,
        [(name, *item) for name, item in facts.imports.items()],
        [(name, *item) for name, item in facts.settings.items()],
    ]


def _extract_python(path: str, text: str, *, is_test: bool) -> list[PyFacts | None]:
    result: list[PyFacts | None] = (
        [None] if path.rsplit("/", 1)[-1] == "__init__.py" and is_pure_barrel(path, text) else []
    )
    if (
        not is_test
        and has_py_signal(text)
        and (facts := analyze_python(text, tree=parsed_ast(path, text))) is not None
        and (facts.routes or facts.has_include or facts.settings)
    ):
        result.append(facts)
    return result


def _test_directory(directory: str) -> bool:
    return any(holds_test_material(p) for p in directory.split("/"))


def python_facts(sources: dict[str, SourceFile], cache: ImportCache | None) -> tuple[dict[str, PyFacts], set[str]]:
    facts, barrels, test_dirs = dict[str, PyFacts](), set[str](), dict[str, bool]()
    stats = session_file_stats() if cache is not None else {}
    for path, source in sources.items():
        if not path.endswith(".py"):
            continue
        directory, _, name = path.rpartition("/")
        if directory not in test_dirs:
            test_dirs[directory] = _test_directory(directory)
        is_test = test_dirs[directory] or name == "conftest.py" or TEST_FILE_NAME.fullmatch(name) is not None
        if is_test and name != "__init__.py":
            continue
        entries = _file_facts(
            source,
            cache,
            lambda text, p=path, test=is_test: _extract_python(p, text, is_test=test),
            _decode_py,
            _encode_py,
            stats,
        )
        if not entries:
            continue
        if entries[0] is None:
            barrels.add(path)
        if (info := entries[-1]) is not None:
            facts[path] = info
    return facts, barrels
