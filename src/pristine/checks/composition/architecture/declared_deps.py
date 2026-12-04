import json
import posixpath
from pathlib import Path, PurePosixPath
from typing import NamedTuple

from pristine.checks.definitions import PathCheck
from pristine.files.classification import is_generated
from pristine.files.path_roles import is_test_path
from pristine.imports.script_imports import (
    SCRIPT_SUFFIXES,
    TsPathConfig,
    TsPathRule,
    candidate_paths,
    find_ts_config,
    script_external_imports,
)
from pristine.reports.findings import Finding, Severity

CHECK_ID = "DEP-15"
PACKAGE_JSON = "package.json"
GIT_ENTRY = ".git"
DECLARATION_SUFFIXES = (".d.ts", ".d.mts", ".d.cts")
SKIP_PREFIXES = ("node:", "virtual:", "bun:", "http://", "https://", "data:", "file:", "#", "/")
ASSET_QUERY_KEYS = frozenset({"raw", "url"})
NODE_BUILTINS = frozenset(
    {"assert", "async_hooks", "buffer", "child_process", "cluster", "console", "constants", "crypto", "dgram"}
    | {"diagnostics_channel", "dns", "domain", "events", "fs", "http", "http2", "https", "inspector", "module"}
    | {"net", "os", "path", "perf_hooks", "process", "punycode", "querystring", "readline", "repl", "stream"}
    | {"string_decoder", "sys", "timers", "tls", "trace_events", "tty", "url", "util", "v8", "vm", "wasi"}
    | {"worker_threads", "zlib"}
)
SUMMARY = (
    "Production JS/TS files importing packages listed only in devDependencies (error) or missing from "
    "package.json altogether (warning). Skips node:/virtual:/bun: specifiers, Node builtins, URLs, "
    "?raw/?url asset queries, tsconfig path aliases, configs, scripts, stories, tests, and .d.ts files."
)


class _PackageDeps(NamedTuple):
    name: str
    runtime: frozenset[str]
    dev: frozenset[str]


def _is_eligible(path: str) -> bool:
    pure = PurePosixPath(path)
    lower_name = pure.name.lower()
    if pure.suffix.lower() not in SCRIPT_SUFFIXES or lower_name.endswith(DECLARATION_SUFFIXES):
        return False
    if is_test_path(pure) or ".config." in lower_name or ".stories." in lower_name:
        return False
    return all(part.lower() not in {"scripts", "vite-plugins"} for part in pure.parts[:-1])


def _dep_keys(data: dict[object, object], key: str) -> set[str]:
    entry = data.get(key)
    return {name for name in entry if isinstance(name, str)} if isinstance(entry, dict) else set()


def _load_package_json(path: Path) -> _PackageDeps | None:
    try:
        raw = json.loads(path.read_text(encoding="utf-8"))
    except OSError, UnicodeDecodeError, ValueError:
        return None
    if not isinstance(raw, dict):
        return None
    data = dict[object, object](raw)
    name = raw_name if isinstance(raw_name := data.get("name"), str) else ""
    runtime = (
        _dep_keys(data, "dependencies") | _dep_keys(data, "peerDependencies") | _dep_keys(data, "optionalDependencies")
    )
    return _PackageDeps(name, frozenset(runtime), frozenset(_dep_keys(data, "devDependencies")))


def _manifest_chain(
    directory: Path,
    manifest_cache: dict[Path, _PackageDeps | None],
    chain_cache: dict[Path, tuple[_PackageDeps, ...]],
) -> tuple[_PackageDeps, ...]:
    trail: list[Path] = []
    cur = directory
    tail: tuple[_PackageDeps, ...] = ()
    while cur not in chain_cache:
        trail.append(cur)
        if (cur / GIT_ENTRY).exists() or cur.parent == cur:
            break
        cur = cur.parent
    else:
        tail = chain_cache[cur]
    chain: tuple[_PackageDeps, ...] = tail
    for node in reversed(trail):
        manifest = node / PACKAGE_JSON
        if manifest not in manifest_cache:
            manifest_cache[manifest] = _load_package_json(manifest) if manifest.is_file() else None
        loaded = manifest_cache[manifest]
        chain = (loaded,) + chain if loaded is not None else chain
        chain_cache[node] = chain
    return chain


def _find_package_deps(
    directory: Path,
    cache: dict[Path, _PackageDeps | None],
    manifest_cache: dict[Path, _PackageDeps | None],
    chain_cache: dict[Path, tuple[_PackageDeps, ...]],
) -> _PackageDeps | None:
    if directory in cache:
        return cache[directory]
    found = _manifest_chain(directory, manifest_cache, chain_cache)
    if not found:
        cache[directory] = None
        return None
    dev = found[0].dev - found[0].runtime
    cache[directory] = _PackageDeps(found[0].name, frozenset[str]().union(*(item.runtime for item in found)) - dev, dev)
    return cache[directory]


def _matches_ts_rule(specifier: str, rule: TsPathRule) -> bool:
    if rule.pattern == "*":
        targets = (
            posixpath.normpath(posixpath.join(rule.base_dir, t.replace("*", specifier, 1))) for t in rule.targets
        )
        return any(Path(cand).is_file() for target in targets for cand in candidate_paths(target))
    if "*" not in rule.pattern:
        return specifier == rule.pattern
    prefix, suffix = rule.pattern.split("*", 1)
    return specifier.startswith(prefix) and specifier.endswith(suffix) and len(specifier) >= len(prefix) + len(suffix)


def _is_ts_alias(specifier: str, config: TsPathConfig | None) -> bool:
    if config is None:
        return False
    if any(_matches_ts_rule(specifier, rule) for rule in config.rules):
        return True
    base_targets = (posixpath.normpath(posixpath.join(base_dir, specifier)) for base_dir in config.base_dirs)
    return any(Path(cand).is_file() for target in base_targets for cand in candidate_paths(target))


def _has_asset_query(specifier: str) -> bool:
    if "?" not in specifier:
        return False
    query = specifier.split("?", 1)[1]
    return any(part.split("=", 1)[0] in ASSET_QUERY_KEYS for part in query.split("&"))


def _package_name(specifier: str) -> str | None:
    cleaned = specifier.strip()
    if not cleaned or cleaned.startswith(SKIP_PREFIXES) or _has_asset_query(cleaned):
        return None
    bare = cleaned.split("?", 1)[0]
    if bare.startswith("@"):
        parts = bare.split("/")
        return f"{parts[0]}/{parts[1]}" if len(parts) > 1 and parts[1] else None
    return bare.split("/", 1)[0]


def _file_findings(path: str, deps: _PackageDeps, ts_config: TsPathConfig | None) -> list[Finding]:
    try:
        text = Path(path).read_text(encoding="utf-8", errors="replace")
    except OSError:
        return []
    if is_generated(text):
        return []
    seen: set[str] = set()
    findings: list[Finding] = []
    for specifier, line in script_external_imports(text, runtime_only=True):
        if _is_ts_alias(specifier, ts_config):
            continue
        pkg = _package_name(specifier)
        if pkg is None or pkg in seen or pkg in NODE_BUILTINS or pkg == deps.name or pkg in deps.runtime:
            continue
        seen.add(pkg)
        if pkg in deps.dev:
            msg = f"production code imports devDependency '{pkg}'; move it to dependencies or remove it"
            findings.append(Finding(path, line, CHECK_ID, Severity.ERROR, msg))
        else:
            msg = f"imports undeclared package '{pkg}' not listed in package.json"
            findings.append(Finding(path, line, CHECK_ID, Severity.WARNING, msg))
    return findings


def check_declared_deps(paths: list[str]) -> list[Finding]:
    pkg_cache: dict[Path, _PackageDeps | None] = {}
    manifest_cache: dict[Path, _PackageDeps | None] = {}
    chain_cache: dict[Path, tuple[_PackageDeps, ...]] = {}
    ts_cache: dict[str, TsPathConfig | None] = {}
    findings: list[Finding] = []
    for path in sorted(set(paths)):
        if not _is_eligible(path):
            continue
        deps = _find_package_deps(Path(path).resolve().parent, pkg_cache, manifest_cache, chain_cache)
        if deps is None:
            continue
        rel_dir = posixpath.dirname(path)
        ts_cfg = ts_cache[rel_dir] if rel_dir in ts_cache else ts_cache.setdefault(rel_dir, find_ts_config(rel_dir))
        findings.extend(_file_findings(path, deps, ts_cfg))
    return findings


CHECK = PathCheck(CHECK_ID, "Declared Package Dependencies", SUMMARY, check_declared_deps)
