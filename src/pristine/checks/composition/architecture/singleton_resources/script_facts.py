import re
from collections import defaultdict

from pristine.files.path_roles import TEST_FILE_NAME, holds_test_material
from pristine.imports.edges import SourceFile
from pristine.imports.repository.roots import nearest_manifest_root

SCRIPT_SUFFIXES = (".ts", ".tsx", ".js", ".jsx", ".mts", ".cts", ".mjs", ".cjs")
EXEMPT_DIRS = frozenset({"tests", "migrations", "scripts", "stories", "storybook"})
JS_SINGLETON_PACKAGES: dict[str, dict[str, tuple[str, bool]]] = {
    "@prisma/client": {"PrismaClient": ("PrismaClient", True)},
    "ioredis": {"default": ("ioredis.Redis", True), "Redis": ("ioredis.Redis", True)},
    "redis": {"createClient": ("redis.createClient", False)},
    "@supabase/supabase-js": {"createClient": ("supabase.createClient", False)},
    "@tanstack/react-query": {"QueryClient": ("QueryClient", True)},
    "openai": {"default": ("openai.OpenAI", True), "OpenAI": ("openai.OpenAI", True)},
    "@anthropic-ai/sdk": {"default": ("Anthropic", True), "Anthropic": ("Anthropic", True)},
    "@mistralai/mistralai": {"Mistral": ("Mistral", True)},
    "@aws-sdk/client-s3": {"S3Client": ("S3Client", True)},
    "@aws-sdk/client-dynamodb": {"DynamoDBClient": ("DynamoDBClient", True)},
    "mongodb": {"MongoClient": ("MongoClient", True)},
    "pg": {"Pool": ("pg.Pool", True)},
    "mysql2": {"createPool": ("mysql2.createPool", False)},
    "mysql2/promise": {"createPool": ("mysql2.createPool", False)},
}
PACKAGE_MARKERS = tuple(JS_SINGLETON_PACKAGES)
IMPORT_RE = re.compile(
    r"""import\s+(?!type\b)(?:(?P<def>[A-Za-z_$][\w$]*)\s*(?:,\s*)?)?(?:\{\s*(?P<named>[^}]*)\})?\s*from\s*['"](?P<pkg>[^'"]+)['"]"""
)
STRIP_COMMENTS_RE = re.compile(r"//[^\n]*|/\*[\s\S]*?\*/")


def is_script_eligible(path: str) -> bool:
    directory, _, name = path.rpartition("/")
    low = name.lower()
    if not low.endswith(SCRIPT_SUFFIXES) or low.endswith((".d.ts", ".d.mts", ".d.cts")):
        return False
    if ".config." in low or ".stories." in low or TEST_FILE_NAME.fullmatch(name) is not None:
        return False
    return not any(p.lower() in EXEMPT_DIRS or holds_test_material(p) for p in directory.split("/"))


def _named_bindings(named: str, pkg_map: dict[str, tuple[str, bool]]) -> list[tuple[str, str, bool]]:
    found: list[tuple[str, str, bool]] = []
    for item in named.split(","):
        part = item.strip()
        if not part or part.startswith("type "):
            continue
        orig, _, alias = part.partition(" as ")
        if (entry := pkg_map.get(orig.strip())) is not None:
            found.append(((alias or orig).strip(), entry[0], entry[1]))
    return found


def _local_bindings(text: str) -> list[tuple[str, str, bool]]:
    found: list[tuple[str, str, bool]] = []
    for match in IMPORT_RE.finditer(text):
        pkg_map = JS_SINGLETON_PACKAGES.get(match.group("pkg"))
        if pkg_map is None:
            continue
        if (default_local := match.group("def")) and "default" in pkg_map:
            key, is_ctor = pkg_map["default"]
            found.append((default_local, key, is_ctor))
        if named := match.group("named"):
            found.extend(_named_bindings(named, pkg_map))
    return found


def _extract_script_singletons(text: str) -> list[tuple[str, int]]:
    if not any(pkg in text for pkg in PACKAGE_MARKERS):
        return []
    cleaned = STRIP_COMMENTS_RE.sub(lambda m: "\n" * m.group(0).count("\n"), text)
    hits: dict[str, int] = {}
    for local, key, is_ctor in _local_bindings(cleaned):
        pat = rf"\bnew\s+{re.escape(local)}\s*\(" if is_ctor else rf"\b{re.escape(local)}\s*\("
        if (match := re.search(pat, cleaned)) is not None:
            line = cleaned.count("\n", 0, match.start()) + 1
            hits[key] = min(line, hits.get(key, line))
    return list(hits.items())


def script_singleton_sites(
    sources: dict[str, SourceFile],
) -> dict[tuple[str, tuple[str, bool]], dict[str, int]]:
    sites: dict[tuple[str, tuple[str, bool]], dict[str, int]] = defaultdict(dict)
    for path, src in sources.items():
        if not is_script_eligible(path):
            continue
        calls = _extract_script_singletons(src.text)
        if not calls:
            continue
        root = nearest_manifest_root(path)
        for key, line in calls:
            modules = sites[root, (key, False)]
            modules[path] = min(line, modules.get(path, line))
    return sites
