import ast
from collections import defaultdict
from pathlib import PurePosixPath

from pristine.checks.composition.ast_names import dotted_name as _dotted_name
from pristine.checks.definitions import PathCheck
from pristine.files.path_roles import is_test_path
from pristine.imports.repository import nearest_manifest_root, repository_import_graph
from pristine.reports.findings import Finding, Severity

CHECK_ID = "DEP-10"
EXEMPT_DIRS = frozenset({"tests", "migrations", "alembic", "scripts"})
EXEMPT_FILES = frozenset({"__main__.py"})
BASE_SETTINGS_TARGET = "pydantic_settings.BaseSettings"
BOTO3_CLIENT = "boto3.client"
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
type _SiteKey = tuple[str, bool]


def _is_eligible_python_file(path: str) -> bool:
    pure = PurePosixPath(path)
    return (
        pure.suffix == ".py"
        and pure.name not in EXEMPT_FILES
        and not is_test_path(pure)
        and all(part.lower() not in EXEMPT_DIRS for part in pure.parts[:-1])
    )


def _bind_import(node: ast.Import, bindings: dict[str, str]) -> None:
    for alias in node.names:
        local = alias.asname or alias.name.split(".")[0]
        bindings[local] = alias.name if alias.asname is not None else local


def _bind_from(node: ast.ImportFrom, bindings: dict[str, str], imported: dict[str, str]) -> None:
    prefix = f"{node.module}." if node.level == 0 and node.module is not None else ""
    for alias in node.names:
        if alias.name == "*":
            continue
        local = alias.asname or alias.name
        imported[local] = alias.name
        if prefix:
            bindings[local] = f"{prefix}{alias.name}"


def _parse_module(text: str) -> _ModuleData | None:
    try:
        tree = ast.parse(text)
    except SyntaxError, ValueError:
        return None
    bindings, imported = dict[str, str](), dict[str, str]()
    for node in ast.walk(tree):
        if isinstance(node, ast.Import):
            _bind_import(node, bindings)
        elif isinstance(node, ast.ImportFrom):
            _bind_from(node, bindings, imported)
    return tree, bindings, imported


def _qualify(name: str, bindings: dict[str, str]) -> str | None:
    head, dot, rest = name.partition(".")
    return None if head not in bindings else f"{bindings[head]}{dot}{rest}"


def _is_base_settings(raw: tuple[str, ...], bindings: dict[str, str]) -> bool:
    return any(_qualify(base, bindings) == BASE_SETTINGS_TARGET for base in raw)


def _inherits_known(
    path: str, raw: tuple[str, ...], known_defs: set[tuple[str, str]], local_names: set[str], imported: dict[str, str]
) -> bool:
    known_names = {name for _, name in known_defs}
    return any(
        (path, base) in known_defs
        if "." not in base and base in local_names
        else base.rsplit(".", 1)[-1] in known_names or imported.get(base) in known_names
        for base in raw
    )


def _settings_classes(modules: dict[str, _ModuleData]) -> tuple[frozenset[str], dict[str, set[str]]]:
    infos = [
        (path, node.name, tuple(name for b in node.bases if (name := _dotted_name(b)) is not None))
        for path, (tree, _, _) in modules.items()
        for node in ast.walk(tree)
        if isinstance(node, ast.ClassDef)
    ]
    local_classes: dict[str, set[str]] = defaultdict(set)
    for path, name, _ in infos:
        local_classes[path].add(name)
    known_defs = {(path, name) for path, name, raw in infos if _is_base_settings(raw, modules[path][1])}
    while added := {
        (p, n)
        for p, n, raw in infos
        if (p, n) not in known_defs and _inherits_known(p, raw, known_defs, local_classes[p], modules[p][2])
    }:
        known_defs.update(added)
    non_settings = {path: {n for n in names if (path, n) not in known_defs} for path, names in local_classes.items()}
    return frozenset(name for _, name in known_defs), non_settings


def _boto3_service_arg(call: ast.Call) -> str | None:
    candidates = [*call.args[:1], *(kw.value for kw in call.keywords if kw.arg == "service_name")]
    return next((arg.value for arg in candidates if isinstance(arg, ast.Constant) and isinstance(arg.value, str)), None)


def _resource_key(
    call: ast.Call, module: _ModuleData, settings_classes: frozenset[str], local_non_settings: set[str]
) -> _SiteKey | None:
    callee = _dotted_name(call.func)
    if callee is None:
        return None
    _, bindings, imported = module
    qualified = _qualify(callee, bindings)
    canonical = None if qualified is None else FACTORY_ALIASES.get(qualified, qualified)
    if canonical == BOTO3_CLIENT:
        service = _boto3_service_arg(call)
        return None if service is None else (f'{BOTO3_CLIENT}("{service}")', False)
    if canonical in SINGLETON_FACTORIES:
        return (canonical, False)
    if "." not in callee:
        resolved = imported.get(callee, callee)
        return (resolved, True) if callee not in local_non_settings and resolved in settings_classes else None
    head, _, tail = callee.rpartition(".")
    root = head.split(".")[0]
    return (tail, True) if tail in settings_classes and (root in bindings or root in imported) else None


def _record_sites(
    path: str,
    app_root: str,
    module: _ModuleData,
    settings_classes: frozenset[str],
    non_settings: set[str],
    sites: dict[tuple[str, _SiteKey], dict[str, int]],
) -> None:
    for call in sorted((n for n in ast.walk(module[0]) if isinstance(n, ast.Call)), key=lambda n: n.lineno):
        key = _resource_key(call, module, settings_classes, non_settings)
        if key is not None and path not in sites[(app_root, key)]:
            sites[(app_root, key)][path] = call.lineno


def _duplicate_finding(path: str, line: int, key: _SiteKey, by_mod: dict[str, int]) -> Finding:
    label, is_settings = key
    others = ", ".join(other for other in sorted(by_mod) if other != path)
    kind, advice = ("settings", SETTINGS_ADVICE) if is_settings else ("resource", RESOURCE_ADVICE)
    message = f"singleton {kind} '{label}' constructed in multiple modules (also in {others}); {advice}"
    return Finding(path, line, CHECK_ID, Severity.ERROR, message)


def check_singleton_resources(paths: list[str]) -> list[Finding]:
    checked = set(paths)
    sources, _ = repository_import_graph(paths)
    eligible = {path: src.text for path, src in sources.items() if _is_eligible_python_file(path)}
    modules = {p: m for p, t in eligible.items() if "class " in t and (m := _parse_module(t)) is not None}
    settings_classes, non_settings = _settings_classes(modules)
    tokens = FACTORY_ROOTS | settings_classes
    extra = {
        p: m
        for p, t in eligible.items()
        if p not in modules and any(k in t for k in tokens) and (m := _parse_module(t))
    }
    modules.update(extra)
    sites: dict[tuple[str, _SiteKey], dict[str, int]] = defaultdict(dict)
    for path, module in modules.items():
        _record_sites(path, nearest_manifest_root(path), module, settings_classes, non_settings.get(path, set()), sites)
    findings = [
        _duplicate_finding(p, ln, key, by_mod)
        for (_, key), by_mod in sorted(sites.items())
        if len(by_mod) > 1
        for p, ln in sorted(by_mod.items())
        if p in checked
    ]
    return sorted(findings, key=lambda f: (f.path, f.line, f.message))


CHECK = PathCheck(CHECK_ID, "Duplicate Singleton Resource Construction", SUMMARY, check_singleton_resources)
