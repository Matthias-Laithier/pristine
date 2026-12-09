import re
from collections import defaultdict
from pathlib import PurePosixPath

from pristine.checks.definitions import PathCheck
from pristine.files.classification import is_generated
from pristine.files.path_roles import PYTEST_CONFTEST, TEST_FILE_NAME, holds_test_material, is_test_path
from pristine.imports.barrels import SCRIPT_INDEX_NAMES, is_pure_barrel
from pristine.imports.edges import ImportEdge, SourceFile
from pristine.imports.import_cache import ImportCache, read_with_stat
from pristine.imports.repository.graph import repository_import_graph
from pristine.imports.repository.session import StatMap, session_file_stats
from pristine.reports.findings import Finding, Severity
from pristine.syntax.match_groups import group_text

CHECK_ID, CACHE_NAME, MIN_NON_BLANK_LINES, ALL_ECOSYSTEMS = "TEST-9", "test-reachability-v1", 20, 2
PYTHON_ECOSYSTEM, SCRIPT_ECOSYSTEM, PYTHON_SUFFIX = "python", "script", ".py"
PACKAGE_INIT, PACKAGE_MAIN, TYPE_DECLARATION_SUFFIXES = "__init__.py", "__main__.py", (".d.ts", ".d.mts", ".d.cts")
SCRIPT_SUFFIXES = frozenset({".ts", ".tsx", ".js", ".jsx", ".mjs", ".cjs", ".mts", ".cts"})
EXEMPT_FILE_NAMES = frozenset({"types.py", "schemas.py", "__main__.py", "conftest.py", "paths.py"})
MIGRATION_FOLDER_NAMES = frozenset({"alembic", "migrate"})
PYTHON_MODULE_RUN = re.compile(r"""['"]-m['"]\s*,\s*['"]([A-Za-z_][\w.]*)['"]""")
MESSAGE = "production module is not imported directly or transitively by any test; add behavioral tests covering it"
SUMMARY = "Non-test production modules (20+ non-blank lines) in an ecosystem with at least one test file that are not imported directly or transitively by any test. Pure barrels, types.py, schemas.py, .d.ts, paths.py, __main__.py, conftest.py, migrations, stories, and generated files are exempt."
EMPTY_MODS: list[str] = []
_DEFAULT_BARREL_FN: object = is_pure_barrel


def _is_test(path: str, dcache: dict[str, bool]) -> bool:
    if "//" in path or (slash := path.rfind("/")) == len(path) - 1:
        return is_test_path(PurePosixPath(path))
    name = path[slash + 1 :]
    if name == PYTEST_CONFTEST or (("test" in name or ".spec." in name) and TEST_FILE_NAME.fullmatch(name) is not None):
        return True
    if slash <= 0:
        return False
    if (parent := path[:slash]) not in dcache:
        dcache[parent] = any(holds_test_material(p) for p in parent.split("/") if p != ".")
    return dcache[parent]


def _ecosystem(path: str) -> str | None:
    if (dot := path.rfind(".")) <= path.rfind("/") + 1:
        return None
    if (sfx := path[dot:]) == PYTHON_SUFFIX or (low := sfx.lower()) == PYTHON_SUFFIX:
        return PYTHON_ECOSYSTEM
    return SCRIPT_ECOSYSTEM if sfx in SCRIPT_SUFFIXES or low in SCRIPT_SUFFIXES else None


def _has_enough_lines(text: str) -> bool:
    if "\r" in text and "\n" not in text:
        return sum(1 for line in text.splitlines() if line.strip()) >= MIN_NON_BLANK_LINES
    count, pos, limit = 0, 0, len(text)
    while pos < limit and count < MIN_NON_BLANK_LINES:
        nl = text.find("\n", pos)
        count += bool(text[pos : limit if nl < 0 else nl].strip())
        pos = limit if nl < 0 else nl + 1
    return count >= MIN_NON_BLANK_LINES


def _dec(raw: object) -> list[object] | None:
    if isinstance(raw, list) and raw and type(raw[0]) is int and all(type(x) is str for x in raw[1:]):
        return [raw[0], *(str(x) for x in raw[1:])]
    return None


def _raw_hit(path: str, cache: ImportCache, stats: StatMap) -> tuple[bool, list[str]] | None:
    raw = cache.raw_hit(path, stats[path]) if path in stats else None
    if not isinstance(raw, list) or not raw or type(raw[0]) is not int:
        return None
    if len(raw) == 1:
        return bool(raw[0]), EMPTY_MODS
    return (bool(raw[0]), [str(m) for m in raw[1:]]) if all(type(x) is str for x in raw[1:]) else None


def _file_facts(path: str, source: SourceFile, cache: ImportCache | None, stats: StatMap) -> tuple[bool, list[str]]:
    sig = None
    if cache is not None:
        if (fast := _raw_hit(path, cache, stats)) is not None:
            return fast
        hit, sig = cache.lookup(path, _dec, stat_result=stats[path]) if path in stats else cache.lookup(path, _dec)
        if hit is not None:
            return bool(hit[1][0]), list(map(str, hit[1][1:]))
    loaded = None if cache is None else read_with_stat(path)
    text = source.text if loaded is None else loaded[0]
    is_init = cache is not None and (path == PACKAGE_INIT or path.endswith("/" + PACKAGE_INIT))
    exempt = is_generated(text) or not _has_enough_lines(text) or (is_init and is_pure_barrel(path, text))
    raw_m = PYTHON_MODULE_RUN.finditer(text) if path.endswith(PYTHON_SUFFIX) and "-m" in text else ()
    mods = list(dict.fromkeys(m for r in raw_m if (m := group_text(r, 1)) is not None and m))
    if cache is not None and loaded is not None:
        cache.record(path, sig, loaded[1], generated=False, encoded=[int(exempt), *mods])
    return exempt, mods


def _is_exempt(p: str, src: SourceFile, cache: ImportCache | None, stats: StatMap, mcache: dict[str, bool]) -> bool:
    slash, name = p.rfind("/"), p[p.rfind("/") + 1 :]
    two_dots = (dot := name.rfind(".")) > 0 and "." in name[:dot]
    low = name.lower() if two_dots else ""
    bad = two_dots and (low.endswith(TYPE_DECLARATION_SUFFIXES) or ".stories." in low or ".config." in low)
    if name in EXEMPT_FILE_NAMES or bad:
        return True
    if slash > 0 and (par := p[:slash]) not in mcache:
        mcache[par] = any((s := x.lower()) in MIGRATION_FOLDER_NAMES or "migration" in s for x in par.split("/"))
    if slash > 0 and mcache[p[:slash]]:
        return True
    if name in SCRIPT_INDEX_NAMES:
        return is_pure_barrel(p, "")
    if _file_facts(p, src, cache, stats)[0]:
        return True
    if name == PACKAGE_INIT:
        return False if cache is not None else is_pure_barrel(p, src.text)
    return False if is_pure_barrel is _DEFAULT_BARREL_FN else is_pure_barrel(p, "")


def _parent_inits(directory: str, inits: set[str], cache: dict[str, tuple[str, ...]]) -> tuple[str, ...]:
    found, cur = list[str](), directory
    while cur:
        if (init := f"{cur}/{PACKAGE_INIT}") in inits:
            found.append(init)
        cur = cur[:idx] if (idx := cur.rfind("/")) > 0 else ""
    if PACKAGE_INIT in inits:
        found.append(PACKAGE_INIT)
    return cache.setdefault(directory, tuple(found))


def _resolve_mod(
    mod: str, srcs: dict[str, SourceFile], by_name: dict[str, list[str]], resolved: dict[str, tuple[str, ...]]
) -> tuple[str, ...]:
    if (cached := resolved.get(mod)) is not None:
        return cached
    if not by_name:
        for path in srcs:
            by_name[path[path.rfind("/") + 1 :]].append(path)
    rel, last = mod.replace(".", "/"), mod.rsplit(".", 1)[-1]
    mf = f"{rel}/{PACKAGE_MAIN}"
    found = [p for p in by_name.get(f"{last}.py", ()) if p == f"{rel}.py" or p.endswith(f"/{rel}.py")]
    found.extend(p for p in by_name.get(PACKAGE_MAIN, ()) if p == mf or p.endswith(f"/{mf}"))
    return resolved.setdefault(mod, tuple(found))


def _enqueue(targets: tuple[str, ...] | list[str], visited: set[str], pending: list[str], skip: str = "") -> None:
    for tgt in targets:
        if tgt != skip and tgt not in visited:
            visited.add(tgt)
            pending.append(tgt)


def _reachable_from(
    starts: list[str], edges: list[ImportEdge], srcs: dict[str, SourceFile], cache: ImportCache | None, stats: StatMap
) -> set[str]:
    outgoing: dict[str, list[str]] = defaultdict(list)
    for edge in edges:
        if edge.source != edge.target:
            outgoing[edge.source].append(edge.target)
    inits = {p for p in srcs if p.endswith(PACKAGE_INIT) and (p == PACKAGE_INIT or p[-12] == "/")}
    dir_inits, by_name = dict[str, tuple[str, ...]](), defaultdict[str, list[str]](list)
    resolved, visited, pending, out_get = dict[str, tuple[str, ...]](), set(starts), list(starts), outgoing.get
    while pending:
        cur = pending.pop()
        if (nbrs := out_get(cur)) is not None:
            _enqueue(nbrs, visited, pending)
        if not cur.endswith(PYTHON_SUFFIX):
            continue
        if inits:
            pdir = cur[:slash] if (slash := cur.rfind("/")) > 0 else ""
            _enqueue(dir_inits.get(pdir) or _parent_inits(pdir, inits, dir_inits), visited, pending)
        if (src := srcs.get(cur)) is None:
            continue
        for mod in _file_facts(cur, src, cache, stats)[1]:
            _enqueue(_resolve_mod(mod, srcs, by_name, resolved), visited, pending, cur)
    return visited


def check_test_reachability(paths: list[str]) -> list[Finding]:
    sources, edges = repository_import_graph(paths)
    dir_tests: dict[str, bool] = {}
    test_paths = {path for path in sources if _is_test(path, dir_tests)}
    test_files = [path for path in test_paths if path != PACKAGE_INIT and not path.endswith("/" + PACKAGE_INIT)]
    tested = {eco for path in test_files if (eco := _ecosystem(path)) is not None}
    if not tested:
        return []
    has_py, both = PYTHON_ECOSYSTEM in tested, len(tested) == ALL_ECOSYSTEMS
    cache, stats = ImportCache.open(CACHE_NAME), session_file_stats()
    reachable = _reachable_from(test_files, edges, sources, cache, stats)
    mcache, seen, untested = dict[str, bool](), set[str](), list[str]()
    for path in paths:
        if path not in sources or path in reachable or path in test_paths or path in seen:
            continue
        seen.add(path)
        if not both and path.endswith(PYTHON_SUFFIX) != has_py and _ecosystem(path) not in tested:
            continue
        if not _is_exempt(path, sources[path], cache, stats, mcache):
            untested.append(path)
    if cache is not None:
        cache.save()
    return [Finding(path, 1, CHECK_ID, Severity.WARNING, MESSAGE) for path in sorted(untested)]


CHECK = PathCheck(CHECK_ID, "Untested Production Modules", SUMMARY, check_test_reachability)
