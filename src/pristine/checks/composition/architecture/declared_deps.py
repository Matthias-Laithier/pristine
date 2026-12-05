import json
import os
import posixpath
from pathlib import Path, PurePosixPath
from typing import NamedTuple

from pristine.checks.definitions import PathCheck
from pristine.files.path_roles import is_test_path
from pristine.files.paths import PathResolver
from pristine.imports import repository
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
PACKAGE_JSON, GIT_ENTRY = "package.json", ".git"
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
    if os.path.splitext(path)[1].lower() not in SCRIPT_SUFFIXES:
        return False
    pure = PurePosixPath(path)
    lower = pure.name.lower()
    if lower.endswith(DECLARATION_SUFFIXES) or ".config." in lower or ".stories." in lower or is_test_path(pure):
        return False
    return all(part.lower() not in {"scripts", "vite-plugins"} for part in pure.parts[:-1])


def _dep_keys(data: dict[object, object], key: str) -> set[str]:
    return {name for name in entry if isinstance(name, str)} if isinstance(entry := data.get(key), dict) else set()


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


def _find_package_deps(directory: str, chain_cache: dict[str, tuple[_PackageDeps, ...]]) -> _PackageDeps | None:
    trail, cur, chain = list[str](), directory, ()
    while cur not in chain_cache:
        trail.append(cur)
        if (parent := posixpath.dirname(cur)) == cur or os.path.exists(posixpath.join(cur, GIT_ENTRY)):
            break
        cur = parent
    else:
        chain = chain_cache[cur]
    for node in reversed(trail):
        manifest = posixpath.join(node, PACKAGE_JSON)
        if os.path.isfile(manifest) and (loaded := _load_package_json(Path(manifest))) is not None:
            chain = (loaded,) + chain
        chain_cache[node] = chain
    if not chain:
        return None
    dev = chain[0].dev - chain[0].runtime
    return _PackageDeps(chain[0].name, frozenset[str]().union(*(item.runtime for item in chain)) - dev, dev)


def _matches_ts_rule(specifier: str, rule: TsPathRule) -> bool:
    if rule.pattern == "*":
        targets = (
            posixpath.normpath(posixpath.join(rule.base_dir, t.replace("*", specifier, 1))) for t in rule.targets
        )
        return any(os.path.isfile(cand) for target in targets for cand in candidate_paths(target))
    if "*" not in rule.pattern:
        return specifier == rule.pattern
    prefix, suffix = rule.pattern.split("*", 1)
    return specifier.startswith(prefix) and specifier.endswith(suffix) and len(specifier) >= len(prefix) + len(suffix)


def _is_ts_alias(specifier: str, config: TsPathConfig | None, alias_cache: dict[tuple[int, str], bool]) -> bool:
    if config is None:
        return False
    key = (id(config), specifier)
    if (cached := alias_cache.get(key)) is not None:
        return cached
    matched = any(_matches_ts_rule(specifier, rule) for rule in config.rules) or any(
        os.path.isfile(cand)
        for base_dir in config.base_dirs
        for cand in candidate_paths(posixpath.normpath(posixpath.join(base_dir, specifier)))
    )
    alias_cache[key] = matched
    return matched


def _package_name(specifier: str) -> str | None:
    cleaned = specifier.strip()
    if not cleaned or cleaned.startswith(SKIP_PREFIXES):
        return None
    bare, _, query = cleaned.partition("?")
    if query and any(part.split("=", 1)[0] in ASSET_QUERY_KEYS for part in query.split("&")):
        return None
    if bare.startswith("@"):
        parts = bare.split("/")
        return f"{parts[0]}/{parts[1]}" if len(parts) > 1 and parts[1] else None
    return bare.split("/", 1)[0]


def _unchecked_package(specifier: str, deps: _PackageDeps) -> str | None:
    pkg = _package_name(specifier)
    return (
        pkg if pkg is not None and pkg not in NODE_BUILTINS and pkg != deps.name and pkg not in deps.runtime else None
    )


def _file_findings(
    path: str, deps: _PackageDeps, ts_config: TsPathConfig | None, alias_cache: dict[tuple[int, str], bool]
) -> list[Finding]:
    if (source := repository.session_read_source(path)) is None:
        return []
    seen, findings = set[str](), list[Finding]()
    for specifier, line in script_external_imports(source.text, runtime_only=True):
        if (pkg := _unchecked_package(specifier, deps)) is None or pkg in seen:
            continue
        if _is_ts_alias(specifier, ts_config, alias_cache):
            continue
        seen.add(pkg)
        if pkg in deps.dev:
            msg = f"production code imports devDependency '{pkg}'; move it to dependencies or remove it"
            findings.append(Finding(path, line, CHECK_ID, Severity.ERROR, msg))
        else:
            msg = f"imports undeclared package '{pkg}' not listed in package.json"
            findings.append(Finding(path, line, CHECK_ID, Severity.WARNING, msg))
    return findings


def _may_report(
    specs: list[tuple[str, int]], deps: _PackageDeps, cfg: TsPathConfig | None, aliases: dict[tuple[int, str], bool]
) -> bool:
    external = (s for s, _ in specs if s.partition("/")[0] not in {".", ".."})
    return any(_unchecked_package(s, deps) is not None and not _is_ts_alias(s, cfg, aliases) for s in external)


def check_declared_deps(paths: list[str]) -> list[Finding]:
    chain_cache: dict[str, tuple[_PackageDeps, ...]] = {}
    dirs: dict[str, tuple[_PackageDeps | None, TsPathConfig | None]] = {}
    alias_cache: dict[tuple[int, str], bool] = {}
    resolver, cwd = PathResolver(cache_ancestors=True), os.getcwd()
    findings: list[Finding] = []
    for path in sorted(set(paths)):
        if not _is_eligible(path):
            continue
        rel_dir = posixpath.dirname(path)
        specs = repository.session_script_specifiers(path)
        if rel_dir not in dirs:
            resolved = posixpath.dirname(resolver.resolve(posixpath.join(cwd, path)))
            deps = _find_package_deps(resolved, chain_cache)
            dirs[rel_dir] = (deps, None if deps is None else find_ts_config(posixpath.join(cwd, rel_dir)))
        deps, ts_cfg = dirs[rel_dir]
        if deps is None:
            continue
        if specs is not None and not _may_report(specs, deps, ts_cfg, alias_cache):
            continue
        findings.extend(_file_findings(path, deps, ts_cfg, alias_cache))
    return findings


CHECK = PathCheck(CHECK_ID, "Declared Package Dependencies", SUMMARY, check_declared_deps)
