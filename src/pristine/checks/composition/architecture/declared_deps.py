import json
import os
import posixpath
from collections.abc import Iterable, Iterator

from pristine.checks.definitions import PathCheck
from pristine.files.classification import is_generated
from pristine.files.path_roles import TEST_FILE_NAME, holds_test_material
from pristine.files.paths import discovered_file_stats, discovery_resolver
from pristine.imports import import_cache, repository, script_imports
from pristine.reports.findings import Finding, Severity

CHECK_ID, CACHE_NAME = "DEP-15", "declared-deps-v1"
PACKAGE_JSON, GIT_ENTRY = "package.json", ".git"
DECLARATION_SUFFIXES = (".d.ts", ".d.mts", ".d.cts")
SKIP_PREFIXES = ("node:", "virtual:", "bun:", "http://", "https://", "data:", "file:", "#", "/")
ASSET_QUERY_KEYS = frozenset({"raw", "url"})
DEV_MESSAGE = "production code imports devDependency '{}'; move it to dependencies or remove it"
MISSING_MESSAGE = "imports undeclared package '{}' not listed in package.json"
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


type _PackageDeps = tuple[str, frozenset[str], frozenset[str]]
type _Issue = tuple[str, Severity, str]
type _Context = tuple[_PackageDeps, script_imports.TsPathConfig | None, dict[str, _Issue | None]]


def _eligible_paths(paths: list[str]) -> Iterator[tuple[str, str]]:
    for path in sorted(set(paths)):
        directory, slash, name = path.rpartition("/")
        if not (lower := name.lower()).endswith(script_imports.SCRIPT_SUFFIXES) or lower.endswith(DECLARATION_SUFFIXES):
            continue
        if "." not in name.lstrip(".") or ".config." in lower or ".stories." in lower or TEST_FILE_NAME.fullmatch(name):
            continue
        yield path, directory.rstrip("/") or (directory + slash)


def _dep_keys(data: dict[object, object], key: str) -> set[str]:
    return {name for name in entry if isinstance(name, str)} if isinstance(entry := data.get(key), dict) else set()


def _load_package_json(path: str) -> _PackageDeps | None:
    try:
        with open(path, encoding="utf-8") as source:
            raw = json.load(source)
    except (OSError, UnicodeDecodeError, ValueError):  # fmt: skip
        return None
    if not isinstance(raw, dict):
        return None
    data = dict[object, object](raw)
    name = raw_name if isinstance(raw_name := data.get("name"), str) else ""
    runtime = (
        _dep_keys(data, "dependencies") | _dep_keys(data, "peerDependencies") | _dep_keys(data, "optionalDependencies")
    )
    return name, frozenset(runtime), frozenset(_dep_keys(data, "devDependencies"))


def _find_package_deps(
    directory: str, cache: dict[str, tuple[_PackageDeps | None, frozenset[str]]]
) -> _PackageDeps | None:
    trail, cur = list[str](), directory
    deps, inherited = None, frozenset[str]()
    while cur not in cache:
        trail.append(cur)
        if (parent := posixpath.dirname(cur)) == cur or os.path.exists(posixpath.join(cur, GIT_ENTRY)):
            break
        cur = parent
    else:
        deps, inherited = cache[cur]
    for node, manifest in ((node, posixpath.join(node, PACKAGE_JSON)) for node in reversed(trail)):
        if os.path.isfile(manifest) and (loaded := _load_package_json(manifest)) is not None:
            name, runtime, local_dev = loaded
            inherited |= runtime
            dev = local_dev - runtime
            deps = name, inherited - dev, dev
        cache[node] = deps, inherited
    return deps


def _matches_ts_rule(specifier: str, rule: script_imports.TsPathRule) -> bool:
    if rule.pattern == "*":
        return _has_local_target(rule.base_dir, (target.replace("*", specifier, 1) for target in rule.targets))
    if not rule.has_wildcard:
        return specifier == rule.pattern
    return (
        specifier.startswith(rule.prefix)
        and specifier.endswith(rule.suffix)
        and len(specifier) >= len(rule.prefix) + len(rule.suffix)
    )


def _has_local_target(base: str, targets: Iterable[str]) -> bool:
    candidates = (posixpath.normpath(posixpath.join(base, target)) for target in targets)
    return any(os.path.isfile(path) for cand in candidates for path in script_imports.candidate_paths(cand))


def _is_ts_alias(specifier: str, config: script_imports.TsPathConfig) -> bool:
    return any(_matches_ts_rule(specifier, rule) for rule in config.rules) or any(
        _has_local_target(base, (specifier,)) for base in config.base_dirs
    )


def _package_name(specifier: str) -> str | None:
    cleaned = specifier.strip()
    if not cleaned or cleaned.startswith(SKIP_PREFIXES):
        return None
    bare, _, query = cleaned.partition("?")
    if query and any(part.split("=", 1)[0] in ASSET_QUERY_KEYS for part in query.split("&")):
        return None
    if not bare.startswith("@"):
        return bare.partition("/")[0]
    return "/".join(parts[:2]) if len(parts := bare.split("/", 2)) > 1 and parts[1] else None


def _issue(specifier: str, deps: _PackageDeps, config: script_imports.TsPathConfig | None) -> _Issue | None:
    if specifier.startswith(("./", "../")) or specifier in {".", ".."} or (pkg := _package_name(specifier)) is None:
        return None
    name, runtime, dev = deps
    if pkg in NODE_BUILTINS or pkg == name or pkg in runtime or (config and _is_ts_alias(specifier, config)):
        return None
    severity, message = (Severity.ERROR, DEV_MESSAGE) if pkg in dev else (Severity.WARNING, MISSING_MESSAGE)
    return pkg, severity, message.format(pkg)


def _runtime_imports(
    path: str, cache: import_cache.ImportCache | None, stats: repository.StatMap
) -> list[tuple[str, int]]:
    if cache is None:
        source = repository.session_read_source(path)
        return [] if source is None else script_imports.script_external_imports(source.text, runtime_only=True)
    decode = import_cache.decode_script_specifiers
    hit, sig = cache.lookup(path, decode, stat_result=stats[path]) if path in stats else cache.lookup(path, decode)
    if hit is not None or (loaded := import_cache.read_with_stat(path)) is None:
        return [] if hit is None else hit[1]
    specs = [] if is_generated(loaded[0]) else script_imports.script_external_imports(loaded[0], runtime_only=True)
    cache.record(path, sig, loaded[1], generated=not specs, encoded=import_cache.encode_script_specifiers(specs))
    return specs


def _issues(specs: list[tuple[str, int]], context: _Context) -> Iterator[tuple[_Issue, int]]:
    deps, config, issue_for = context
    for specifier, line in specs:
        try:
            issue = issue_for[specifier]
        except KeyError:
            issue_for[specifier] = issue = _issue(specifier, deps, config)
        if issue is not None:
            yield issue, line


def _contexts(paths: list[str]) -> Iterator[tuple[str, _Context]]:
    chain_cache, dirs = dict[str, tuple[_PackageDeps | None, frozenset[str]]](), dict[str, _Context | None]()
    issues = dict[tuple[_PackageDeps, script_imports.TsPathConfig | None], dict[str, _Issue | None]]()
    resolver, stats = discovery_resolver(cwd := os.getcwd()), discovered_file_stats() or {}

    def context_for(path: str, rel_dir: str) -> _Context | None:
        if any(p.lower() in {"scripts", "vite-plugins"} or holds_test_material(p) for p in rel_dir.split("/")):
            return None
        absolute = posixpath.join(cwd, path)
        resolved = posixpath.dirname(resolver.resolve(absolute, symlink=False if absolute in stats else None))
        if not resolved or (deps := _find_package_deps(resolved, chain_cache)) is None:
            return None
        cfg = script_imports.find_ts_config(posixpath.join(cwd, rel_dir))
        return deps, cfg, issues.setdefault((deps, cfg), {})

    for path, rel_dir in _eligible_paths(paths):
        if rel_dir not in dirs:
            dirs[rel_dir] = context_for(path, rel_dir)
        if (context := dirs[rel_dir]) is not None:
            yield path, context


def check_declared_deps(paths: list[str]) -> list[Finding]:
    findings, cache = list[Finding](), import_cache.ImportCache.open(CACHE_NAME)
    stats = repository.session_file_stats() if cache is not None else {}
    for path, context in _contexts(paths):
        specs = repository.session_script_specifiers(path)
        if specs is not None and (not specs or next(_issues(specs, context), None) is None):
            continue
        issues: dict[str, tuple[Severity, str, int]] = {}
        for (pkg, severity, message), line in _issues(_runtime_imports(path, cache, stats), context):
            issues.setdefault(pkg, (severity, message, line))
        findings.extend(Finding(path, line, CHECK_ID, severity, message) for severity, message, line in issues.values())
    if cache is not None:
        cache.save()
    return findings


CHECK = PathCheck(CHECK_ID, "Declared Package Dependencies", SUMMARY, check_declared_deps)
