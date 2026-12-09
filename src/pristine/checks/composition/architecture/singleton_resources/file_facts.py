import ast
import os
import re
import unicodedata
from collections.abc import Sequence
from functools import lru_cache

from pristine.checks.composition.ast_names import dotted_name as _dotted_name
from pristine.files.path_roles import PYTEST_CONFTEST, TEST_FILE_NAME, holds_test_material
from pristine.imports import import_cache
from pristine.imports.edges import FileSignature, SourceFile
from pristine.imports.repository.session import parsed_ast
from pristine.reports.outcomes import Checked, SingletonFacts

BOTO3_CLIENT = "boto3.client"
SINGLETON_FACTORIES = frozenset(
    {"sqlalchemy.create_engine", "sqlalchemy.ext.asyncio.create_async_engine", "asyncpg.create_pool", "redis.Redis"}
    | {"psycopg_pool.ConnectionPool", "psycopg_pool.AsyncConnectionPool", "pymongo.MongoClient", "redis.from_url"}
    | {"motor.motor_asyncio.AsyncIOMotorClient", "redis.ConnectionPool", "redis.asyncio.Redis", "httpx.AsyncClient"}
    | {"redis.asyncio.from_url", "httpx.Client", "aiohttp.ClientSession", "requests.Session", "openai.OpenAI"}
    | {"openai.AsyncOpenAI", "anthropic.Anthropic", "anthropic.AsyncAnthropic", "mistralai.Mistral", "boto3.Session"}
    | {BOTO3_CLIENT, "qdrant_client.QdrantClient", "qdrant_client.AsyncQdrantClient"}
)
FACTORY_ALIASES = {"redis.Redis.from_url": "redis.from_url", "redis.asyncio.Redis.from_url": "redis.asyncio.from_url"}
FACTORY_ROOTS = frozenset(name.split(".", 1)[0] for name in SINGLETON_FACTORIES)
FACTORY_PATTERN = re.compile("|".join(sorted(FACTORY_ROOTS)))
EXEMPT_DIRS = frozenset({"tests", "migrations", "alembic", "scripts"})

type Facts = Sequence[tuple[str, int]]


@lru_cache(maxsize=8192)
def _exempt(directory: str) -> bool:
    return any(p.lower() in EXEMPT_DIRS or holds_test_material(p) for p in directory.split("/"))


def is_eligible(path: str) -> bool:
    directory, _, name = path.rpartition("/")
    return (
        name.endswith(".py")
        and name not in {PYTEST_CONFTEST, "__main__.py"}
        and not _exempt(directory)
        and TEST_FILE_NAME.fullmatch(name) is None
    )


def _record_import(node: ast.Import | ast.ImportFrom, bindings: dict[str, str], imported: dict[str, str]) -> None:
    if isinstance(node, ast.Import):
        roots = ((a, a.name.split(".", 1)[0]) for a in node.names)
        bindings.update((a.asname or root, a.name if a.asname is not None else root) for a, root in roots)
        return
    prefix = f"{node.module}." if node.level == 0 and node.module is not None else ""
    for a in node.names:
        if a.name != "*":
            imported[loc := a.asname or a.name] = a.name
            bindings.update({loc: f"{prefix}{a.name}"} if prefix else {})


def _bindings(tree: ast.Module) -> tuple[dict[str, str], dict[str, str], list[ast.ClassDef]]:
    bindings, imported, classes = dict[str, str](), dict[str, str](), list[ast.ClassDef]()
    pending = tree.body[::-1]
    while pending:
        stmt = pending.pop()
        if isinstance(stmt, (ast.Import, ast.ImportFrom)):
            _record_import(stmt, bindings, imported)
        elif isinstance(stmt, ast.ClassDef):
            classes.append(stmt)
        kids = [c for a in ("body", "orelse", "finalbody") for c in (getattr(stmt, a, None) or ())]
        branches = getattr(stmt, "handlers", ()) or getattr(stmt, "cases", ())
        pending.extend(reversed([*kids, *(c for b in branches for c in b.body)]))
    return bindings, imported, classes


def _qualify(name: str, bindings: dict[str, str]) -> str | None:
    head, dot, rest = name.partition(".")
    return None if head not in bindings else f"{bindings[head]}{dot}{rest}"


def _factory_key(call: ast.Call, canonical: str | None) -> str | None:
    if canonical is None:
        return None
    canonical = FACTORY_ALIASES.get(canonical, canonical)
    if canonical == BOTO3_CLIENT:
        args = [*call.args[:1], *(kw.value for kw in call.keywords if kw.arg == "service_name")]
        svc = next((a.value for a in args if isinstance(a, ast.Constant) and isinstance(a.value, str)), None)
        return None if svc is None else f'{BOTO3_CLIENT}("{svc}")'
    return canonical if canonical in SINGLETON_FACTORIES else None


def _class_facts(
    classes: list[ast.ClassDef], bindings: dict[str, str], imported: dict[str, str]
) -> list[tuple[str, int]]:
    local = {cls.name for cls in classes}
    bases = ((cls.name, base) for cls in classes for node in cls.bases if (base := _dotted_name(node)) is not None)
    facts = []
    for name, base in bases:
        if _qualify(base, bindings) == "pydantic_settings.BaseSettings":
            facts.append((f"D:{name}", 0))
        if base in local:
            facts.append((f"L:{name}:{base}", 0))
            continue
        facts.append((f"E:{name}:{base.rsplit('.', 1)[-1]}", 0))
        if base in imported:
            facts.append((f"E:{name}:{imported[base]}", 0))
    return facts


def _call_facts(
    tree: ast.Module, bindings: dict[str, str], imported: dict[str, str], local: set[str]
) -> list[tuple[str, int]]:
    calls, settings = dict[str, int](), dict[str, int]()
    nodes = (
        (node, name)
        for node in ast.walk(tree)
        if isinstance(node, ast.Call) and (name := _dotted_name(node.func)) is not None
    )
    for node, callee in nodes:
        head, dot, tail = callee.rpartition(".")
        canonical = _qualify(callee, bindings)
        if (key := _factory_key(node, canonical)) is not None:
            calls[key] = min(node.lineno, calls.get(key, node.lineno))
        elif canonical == BOTO3_CLIENT:
            continue
        elif not dot:
            label = f"{imported.get(callee, callee)}:{callee if callee in local else ''}"
            settings[label] = min(node.lineno, settings.get(label, node.lineno))
        elif (root := head.split(".", 1)[0]) in bindings or root in imported:
            label = f"{tail}:"
            settings[label] = min(node.lineno, settings.get(label, node.lineno))
    packed = "\n".join(f"{label}:{line}" for label, line in settings.items())
    if packed:
        calls[packed] = -1
    return list(calls.items())


def extract_tree(tree: ast.Module | None, text: str, *, classes_only: bool = False) -> list[tuple[str, int]]:
    if "(" not in text or tree is None:
        return []
    bindings, imported, classes = _bindings(tree)
    classes = classes if "class " in text else []
    facts = _class_facts(classes, bindings, imported)
    normalized = unicodedata.normalize("NFKC", text) if facts else ""
    if facts and ("pydantic_settings" not in normalized or "BaseSettings" not in normalized):
        facts = [(key, line) for key, line in facts if not key.startswith("D:")]
    return facts if classes_only else facts + _call_facts(tree, bindings, imported, {c.name for c in classes})


def extract(path: str, text: str, *, classes_only: bool = False) -> list[tuple[str, int]]:
    tree = parsed_ast(path, text) if "(" in text else None
    return extract_tree(tree, text, classes_only=classes_only)


def worker_facts(path: str, text: str, tree: ast.Module | None) -> SingletonFacts | None:
    return tuple(extract_tree(tree, text)) if is_eligible(path) else None


def may_call(text: str, settings: set[str]) -> bool:
    if "(" not in text:
        return False
    normalized = unicodedata.normalize("NFKC", text)
    return FACTORY_PATTERN.search(normalized) is not None or any(name in normalized for name in settings)


def file_facts(
    source: SourceFile,
    cache: import_cache.ImportCache,
    stats: dict[str, os.stat_result | None],
    outcome: Checked | None,
) -> Facts:
    path, decode = source.path, import_cache.decode_script_specifiers
    if outcome is not None and (worker := outcome.singleton_facts) is not None:
        return _record_worker(path, worker, outcome.source_signature, cache)
    hit, sig = cache.lookup(path, decode, stat_result=stats[path]) if path in stats else cache.lookup(path, decode)
    if hit is not None:
        return hit[1]
    loaded = import_cache.read_with_stat(source.path)
    facts = extract(source.path, source.text if loaded is None else loaded[0])
    if loaded is not None:
        cache.record(
            source.path, sig, loaded[1], generated=not facts, encoded=import_cache.encode_script_specifiers(facts)
        )
    return facts


def _record_worker(
    path: str, facts: SingletonFacts, signature: FileSignature | None, cache: import_cache.ImportCache
) -> Facts:
    if signature is not None:
        cache.record(path, signature, signature, generated=not facts, encoded=[value for row in facts for value in row])
    return facts
