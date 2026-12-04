import ast
from collections import defaultdict
from collections.abc import Iterable
from pathlib import PurePosixPath

from pristine.checks.composition.ast_names import dotted_name as _dotted_name
from pristine.checks.definitions import PathCheck
from pristine.files.path_roles import is_test_path
from pristine.imports.repository import nearest_manifest_root, parsed_ast, repository_import_graph
from pristine.reports.findings import Finding, Severity

CHECK_ID = "DEP-10"
EXEMPT_DIRS = frozenset({"tests", "migrations", "alembic", "scripts"})
BASE_SETTINGS_TARGET, BOTO3_CLIENT = "pydantic_settings.BaseSettings", "boto3.client"
SINGLETON_FACTORIES = frozenset(
    {"sqlalchemy.create_engine", "sqlalchemy.ext.asyncio.create_async_engine", "asyncpg.create_pool"}
    | {"psycopg_pool.ConnectionPool", "psycopg_pool.AsyncConnectionPool", "pymongo.MongoClient"}
    | {"motor.motor_asyncio.AsyncIOMotorClient", "redis.Redis", "redis.from_url", "redis.ConnectionPool"}
    | {"redis.asyncio.Redis", "redis.asyncio.from_url", "httpx.AsyncClient", "httpx.Client"}
    | {"aiohttp.ClientSession", "requests.Session", "openai.OpenAI", "openai.AsyncOpenAI"}
    | {"anthropic.Anthropic", "anthropic.AsyncAnthropic", "mistralai.Mistral", "boto3.Session", BOTO3_CLIENT}
    | {"qdrant_client.QdrantClient", "qdrant_client.AsyncQdrantClient"}
)
FACTORY_ROOTS = frozenset(name.split(".", 1)[0] for name in SINGLETON_FACTORIES)
FACTORY_ALIASES = {"redis.Redis.from_url": "redis.from_url", "redis.asyncio.Redis.from_url": "redis.asyncio.from_url"}
SETTINGS_ADVICE = "construct once with @lru_cache or in lifespan/composition root and inject it"
RESOURCE_ADVICE = "construct once in lifespan/composition root and inject it"
SUMMARY = (
    "Detects heavyweight singleton resources (database engines/pools, Redis clients, HTTP client pools, "
    "AI/vector/cloud SDK clients, and pydantic-settings BaseSettings subclasses) constructed in more than "
    "one non-test Python module. Tests, migrations, alembic, scripts, and __main__.py are exempt."
)

type _ModuleData = tuple[ast.Module, dict[str, str], dict[str, str]]
type _ClassInfo = tuple[str, str, tuple[str, ...]]
type _SiteKey = tuple[str, bool]
type _SiteMap = dict[tuple[str, _SiteKey], dict[str, int]]


def _is_eligible_python_file(path: str) -> bool:
    if not path.endswith(".py") or path in {"__main__.py"} or path.endswith("/__main__.py"):
        return False
    pure = PurePosixPath(path)
    return not is_test_path(pure) and all(part.lower() not in EXEMPT_DIRS for part in pure.parts[:-1])


def _mentions_any(text: str, tokens: Iterable[str]) -> bool:
    return not text.isascii() or any(tok in text for tok in tokens)


def _record_import(node: ast.AST, bindings: dict[str, str], imported: dict[str, str]) -> None:
    if isinstance(node, ast.Import):
        for a in node.names:
            local = a.asname or a.name.split(".")[0]
            bindings[local] = a.name if a.asname is not None else local
        return
    if not isinstance(node, ast.ImportFrom):
        return
    prefix = f"{node.module}." if node.level == 0 and node.module is not None else ""
    for a in node.names:
        if a.name == "*":
            continue
        local = a.asname or a.name
        imported[local] = a.name
        if prefix:
            bindings[local] = f"{prefix}{a.name}"


def _parse_module(path: str, text: str) -> _ModuleData | None:
    if (tree := parsed_ast(path, text)) is None:
        return None
    bindings, imported = dict[str, str](), dict[str, str]()
    for node in ast.walk(tree):
        if isinstance(node, (ast.Import, ast.ImportFrom)):
            _record_import(node, bindings, imported)
    return tree, bindings, imported


def _qualify(name: str, bindings: dict[str, str]) -> str | None:
    head, dot, rest = name.partition(".")
    return None if head not in bindings else f"{bindings[head]}{dot}{rest}"


def _inherits_known(
    p: str, raw: tuple[str, ...], known: set[tuple[str, str]], local: set[str], imp: dict[str, str]
) -> bool:
    names = {n for _, n in known}
    return any(
        (p, b) in known if "." not in b and b in local else b.rsplit(".", 1)[-1] in names or imp.get(b) in names
        for b in raw
    )


def _class_bases(node: ast.ClassDef) -> tuple[str, ...]:
    return tuple(x for b in node.bases if (x := _dotted_name(b)) is not None)


def _load_classes(
    paths: list[str], eligible: dict[str, str], modules: dict[str, _ModuleData], locals_map: dict[str, set[str]]
) -> list[_ClassInfo]:
    found: list[_ClassInfo] = []
    for path in paths:
        if (mod := modules.get(path) or _parse_module(path, eligible[path])) is None:
            continue
        modules[path] = mod
        classes = [(path, n.name, _class_bases(n)) for n in ast.walk(mod[0]) if isinstance(n, ast.ClassDef)]
        found.extend(classes)
        locals_map[path].update(name for _, name, _ in classes)
    return found


def _discover_settings(
    eligible: dict[str, str], modules: dict[str, _ModuleData]
) -> tuple[frozenset[str], dict[str, set[str]]]:
    locals_map: dict[str, set[str]] = defaultdict(set)
    direct = [
        p
        for p, t in eligible.items()
        if "class " in t and (not t.isascii() or ("BaseSettings" in t and "pydantic_settings" in t))
    ]
    infos = _load_classes(direct, eligible, modules, locals_map)
    known = {(p, n) for p, n, raw in infos if any(_qualify(b, modules[p][1]) == BASE_SETTINGS_TARGET for b in raw)}
    if not known:
        return frozenset[str](), {}
    scanned = set(direct)
    while True:
        names = {n for _, n in known}
        extra = [p for p, t in eligible.items() if p not in scanned and "class " in t and _mentions_any(t, names)]
        scanned.update(extra)
        infos.extend(_load_classes(extra, eligible, modules, locals_map))
        added = {
            (p, n)
            for p, n, raw in infos
            if (p, n) not in known and _inherits_known(p, raw, known, locals_map[p], modules[p][2])
        }
        if not added:
            break
        known.update(added)
    return frozenset(n for _, n in known), {p: {n for n in ns if (p, n) not in known} for p, ns in locals_map.items()}


def _resource_key(call: ast.Call, mod: _ModuleData, settings: frozenset[str], ns: set[str]) -> _SiteKey | None:
    if (callee := _dotted_name(call.func)) is None:
        return None
    _, bindings, imported = mod
    qualified = _qualify(callee, bindings)
    canonical = None if qualified is None else FACTORY_ALIASES.get(qualified, qualified)
    if canonical == BOTO3_CLIENT:
        args = [*call.args[:1], *(kw.value for kw in call.keywords if kw.arg == "service_name")]
        svc = next((a.value for a in args if isinstance(a, ast.Constant) and isinstance(a.value, str)), None)
        return None if svc is None else (f'{BOTO3_CLIENT}("{svc}")', False)
    if canonical in SINGLETON_FACTORIES:
        return (canonical, False)
    if "." not in callee:
        resolved = imported.get(callee, callee)
        return (resolved, True) if callee not in ns and resolved in settings else None
    head, _, tail = callee.rpartition(".")
    return (tail, True) if tail in settings and ((r := head.split(".")[0]) in bindings or r in imported) else None


def _record_sites(path: str, mod: _ModuleData, settings: frozenset[str], ns: set[str], sites: _SiteMap) -> None:
    app_root = nearest_manifest_root(path)
    for call in sorted((n for n in ast.walk(mod[0]) if isinstance(n, ast.Call)), key=lambda n: n.lineno):
        if (key := _resource_key(call, mod, settings, ns)) is not None:
            sites[(app_root, key)].setdefault(path, call.lineno)


def _duplicate_finding(path: str, line: int, key: _SiteKey, by_mod: dict[str, int]) -> Finding:
    others = ", ".join(other for other in sorted(by_mod) if other != path)
    kind, advice = ("settings", SETTINGS_ADVICE) if key[1] else ("resource", RESOURCE_ADVICE)
    msg = f"singleton {kind} '{key[0]}' constructed in multiple modules (also in {others}); {advice}"
    return Finding(path, line, CHECK_ID, Severity.ERROR, msg)


def check_singleton_resources(paths: list[str]) -> list[Finding]:
    if not any(_is_eligible_python_file(p) for p in paths):
        return []
    checked, (sources, _) = set(paths), repository_import_graph(paths)
    eligible = {path: src.text for path, src in sources.items() if _is_eligible_python_file(path)}
    modules: dict[str, _ModuleData] = {}
    settings, non_settings = _discover_settings(eligible, modules)
    tokens = FACTORY_ROOTS | settings
    for path, text in eligible.items():
        if path not in modules and _mentions_any(text, tokens) and (mod := _parse_module(path, text)) is not None:
            modules[path] = mod
    sites: _SiteMap = defaultdict(dict)
    for path, module in modules.items():
        _record_sites(path, module, settings, non_settings.get(path, set()), sites)
    findings = [
        _duplicate_finding(p, ln, k, m)
        for (_, k), m in sorted(sites.items())
        if len(m) > 1
        for p, ln in sorted(m.items())
        if p in checked
    ]
    return sorted(findings, key=lambda f: (f.path, f.line, f.message))


CHECK = PathCheck(CHECK_ID, "Duplicate Singleton Resource Construction", SUMMARY, check_singleton_resources)
