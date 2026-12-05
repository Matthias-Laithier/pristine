import os
import re
from collections import defaultdict
from pathlib import PurePosixPath

from pristine.checks.definitions import PathCheck
from pristine.files.classification import is_generated
from pristine.files.path_roles import PYTEST_CONFTEST, TEST_FILE_NAME, holds_test_material, is_test_path
from pristine.imports.barrels import SCRIPT_INDEX_NAMES, is_pure_barrel
from pristine.imports.edges import ImportEdge, SourceFile
from pristine.imports.import_cache import ImportCache, read_with_stat
from pristine.imports.repository import repository_import_graph
from pristine.reports.findings import Finding, Severity
from pristine.services.outcome_cache import current_cache_session
from pristine.syntax.match_groups import group_text

CHECK_ID, CACHE_NAME, MIN_NON_BLANK_LINES = "TEST-9", "test-reachability-v1", 20
PYTHON_ECOSYSTEM, SCRIPT_ECOSYSTEM = "python", "script"
PYTHON_SUFFIX, PACKAGE_INIT, PACKAGE_MAIN_STEM = ".py", "__init__.py", "__main__"
SCRIPT_SUFFIXES = frozenset({".ts", ".tsx", ".js", ".jsx", ".mjs", ".cjs", ".mts", ".cts"})
EXEMPT_FILE_NAMES = frozenset({"types.py", "schemas.py", "__main__.py", "conftest.py", "paths.py"})
TYPE_DECLARATION_SUFFIXES = (".d.ts", ".d.mts", ".d.cts")
MIGRATION_FOLDER_NAMES = frozenset({"alembic", "migrate"})
PYTHON_MODULE_RUN = re.compile(r"""['"]-m['"]\s*,\s*['"]([A-Za-z_][\w.]*)['"]""")
MESSAGE = "production module is not imported directly or transitively by any test; add behavioral tests covering it"


def _is_test(path: str, dcache: dict[str, bool]) -> bool:
    if "//" in path or path.endswith("/"):
        return is_test_path(PurePosixPath(path))
    slash, name = path.rfind("/"), path[path.rfind("/") + 1 :]
    if name == PYTEST_CONFTEST or (("test" in name or ".spec." in name) and TEST_FILE_NAME.fullmatch(name) is not None):
        return True
    if slash <= 0:
        return False
    parent = path[:slash]
    if parent not in dcache:
        dcache[parent] = any(holds_test_material(p) for p in parent.split("/") if p != ".")
    return dcache[parent]


def _ecosystem(path: str) -> str | None:
    if (dot := path.rfind(".")) <= path.rfind("/") + 1:
        return None
    suffix = path[dot:].lower()
    return PYTHON_ECOSYSTEM if suffix == PYTHON_SUFFIX else (SCRIPT_ECOSYSTEM if suffix in SCRIPT_SUFFIXES else None)


def _has_enough_lines(text: str) -> bool:
    if "\r" in text and "\n" not in text:
        return sum(1 for line in text.splitlines() if line.strip()) >= MIN_NON_BLANK_LINES
    count, pos, limit = 0, 0, len(text)
    while pos < limit and count < MIN_NON_BLANK_LINES:
        nl = text.find("\n", pos)
        count += bool(text[pos : limit if nl < 0 else nl].strip())
        pos = limit if nl < 0 else nl + 1
    return count >= MIN_NON_BLANK_LINES


def _decode_entry(raw: object) -> list[object] | None:
    if not isinstance(raw, list) or not raw or type(raw[0]) is not int:
        return None
    return [raw[0], *(str(x) for x in raw[1:])] if all(type(x) is str for x in raw[1:]) else None


def _open_cache() -> ImportCache | None:
    session = current_cache_session()
    if session is None or os.path.realpath(os.getcwd()) != os.path.realpath(session.cwd):
        return None
    return None if (opened := session.open_data_store(CACHE_NAME)) is None else ImportCache(*opened)


def _file_facts(path: str, source: SourceFile, cache: ImportCache | None) -> tuple[bool, list[str]]:
    is_py, is_init = path.endswith(PYTHON_SUFFIX), path == PACKAGE_INIT or path.endswith("/" + PACKAGE_INIT)
    if cache is None:
        text = source.text
        raw_m = PYTHON_MODULE_RUN.finditer(text) if is_py and "-m" in text else ()
        mods = list(dict.fromkeys(m for r in raw_m if (m := group_text(r, 1)) is not None and m))
        return is_generated(text) or not _has_enough_lines(text), mods
    hit, sig = cache.lookup(path, _decode_entry)
    if hit is not None:
        return bool(hit[1][0]), [str(m) for m in hit[1][1:]]
    loaded = read_with_stat(path)
    text = source.text if loaded is None else loaded[0]
    exempt = is_generated(text) or not _has_enough_lines(text) or (is_init and is_pure_barrel(path, text))
    raw_m = PYTHON_MODULE_RUN.finditer(text) if is_py and "-m" in text else ()
    mods = list(dict.fromkeys(m for r in raw_m if (m := group_text(r, 1)) is not None and m))
    if loaded is not None:
        cache.record(path, sig, loaded[1], generated=False, encoded=[int(exempt), *mods])
    return exempt, mods


def _is_exempt_production_file(path: str, source: SourceFile, cache: ImportCache | None) -> bool:
    slash = path.rfind("/")
    name, low = path[slash + 1 :], path[slash + 1 :].lower()
    if name in EXEMPT_FILE_NAMES or low.endswith(TYPE_DECLARATION_SUFFIXES) or ".stories." in low or ".config." in low:
        return True
    if slash > 0 and any(
        (p := part.lower()) in MIGRATION_FOLDER_NAMES or "migration" in p for part in path[:slash].split("/")
    ):
        return True
    if name in SCRIPT_INDEX_NAMES:
        return is_pure_barrel(path, "")
    if _file_facts(path, source, cache)[0]:
        return True
    if cache is not None and name == PACKAGE_INIT:
        return False
    return is_pure_barrel(path, source.text if name == PACKAGE_INIT else "")


def _add_suffixes(by_suffix: dict[str, list[str]], parts: list[str], path: str) -> None:
    for index in range(len(parts)):
        by_suffix[".".join(parts[index:])].append(path)


def _python_module_targets(sources: dict[str, SourceFile]) -> dict[str, list[str]]:
    by_suffix: dict[str, list[str]] = defaultdict(list)
    for path in sources:
        if not path.endswith(PYTHON_SUFFIX):
            continue
        parts = path[: -len(PYTHON_SUFFIX)].split("/")
        _add_suffixes(by_suffix, parts, path)
        if len(parts) > 1 and parts[-1] == PACKAGE_MAIN_STEM:
            _add_suffixes(by_suffix, parts[:-1], path)
    return by_suffix


def _parent_inits(current: str, inits: set[str]) -> list[str]:
    found, idx = list[str](), current.rfind("/")
    while idx > 0:
        if (init := f"{current[:idx]}/{PACKAGE_INIT}") in inits:
            found.append(init)
        idx = current.rfind("/", 0, idx)
    return [*found, PACKAGE_INIT] if PACKAGE_INIT in inits else found


def _m_targets(
    cur: str, srcs: dict[str, SourceFile], cache: ImportCache | None, tbox: list[dict[str, list[str]] | None]
) -> list[str]:
    if (src := srcs.get(cur)) is None or not (mods := _file_facts(cur, src, cache)[1]):
        return []
    targets = tbox[0] if tbox[0] is not None else _python_module_targets(srcs)
    tbox[0] = targets
    return [t for mod in mods for t in targets.get(mod, ()) if t != cur]


def _reachable_from(
    starts: list[str], edges: list[ImportEdge], srcs: dict[str, SourceFile], cache: ImportCache | None
) -> set[str]:
    outgoing: dict[str, set[str]] = defaultdict(set)
    for edge in edges:
        if edge.source != edge.target:
            outgoing[edge.source].add(edge.target)
    inits = {p for p in srcs if p == PACKAGE_INIT or p.endswith("/" + PACKAGE_INIT)}
    tbox: list[dict[str, list[str]] | None] = [None]
    visited, pending = set(starts), list(starts)
    while pending:
        cur = pending.pop()
        neighbors = list(outgoing.get(cur, ()))
        if cur.endswith(PYTHON_SUFFIX):
            neighbors.extend(_parent_inits(cur, inits) if inits else ())
            neighbors.extend(_m_targets(cur, srcs, cache, tbox))
        unseen = [t for t in neighbors if t not in visited]
        visited.update(unseen)
        pending.extend(unseen)
    return visited


def check_test_reachability(paths: list[str]) -> list[Finding]:
    sources, edges = repository_import_graph(paths)
    dir_tests: dict[str, bool] = {}
    test_paths = {path for path in sources if _is_test(path, dir_tests)}
    test_files = [path for path in test_paths if path != PACKAGE_INIT and not path.endswith("/" + PACKAGE_INIT)]
    tested_ecosystems = {eco for path in test_files if (eco := _ecosystem(path)) is not None}
    if not tested_ecosystems:
        return []
    cache = _open_cache()
    reachable = _reachable_from(test_files, edges, sources, cache)
    findings = [
        Finding(path, 1, CHECK_ID, Severity.WARNING, MESSAGE)
        for path in sorted(set(paths))
        if path in sources
        and path not in reachable
        and path not in test_paths
        and _ecosystem(path) in tested_ecosystems
        and not _is_exempt_production_file(path, sources[path], cache)
    ]
    if cache is not None:
        cache.save()
    return findings


CHECK = PathCheck(
    CHECK_ID,
    "Untested Production Modules",
    "Non-test production modules (20+ non-blank lines) in an ecosystem with at least one test file that are "
    "not imported directly or transitively by any test. Pure barrels, types.py, schemas.py, .d.ts, paths.py, "
    "__main__.py, conftest.py, migrations, stories, and generated files are exempt.",
    check_test_reachability,
)
