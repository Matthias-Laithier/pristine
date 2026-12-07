import os
import stat
import threading
from collections.abc import Iterator

from pristine.imports.script_imports.tsconfig_loader import TsPathConfig, TsPathRule, dir_ts_config, norm_path


class TsConfigLookup:
    def __init__(self, git_roots: dict[str, str | None] | None = None) -> None:
        self._lock = threading.RLock()
        self._cache: dict[str, TsPathConfig | None] = {}
        self._resolved: dict[str, str] = {}
        self._git_roots = git_roots

    def _resolve_abs(self, path: str) -> str:
        cached = self._resolved.get(path)
        if cached is not None:
            return cached
        if path == "/":
            self._resolved["/"] = "/"
            return "/"
        if "//" in path or "/./" in path or "/../" in path or path.endswith(("/.", "/..", "/")):
            resolved = os.path.realpath(path)
            self._resolved[path] = resolved
            return resolved
        parent, _, leaf = path.rpartition("/")
        resolved_parent = self._resolve_abs(parent or "/")
        candidate = f"/{leaf}" if resolved_parent == "/" else f"{resolved_parent}/{leaf}"
        try:
            meta = os.lstat(candidate)
        except OSError:
            resolved = os.path.realpath(candidate)
        else:
            resolved = os.path.realpath(candidate) if stat.S_ISLNK(meta.st_mode) else candidate
        self._resolved[path] = resolved
        return resolved

    def _resolve_dir(self, directory: str, base_dir: str | None) -> str:
        if not directory or directory == ".":
            resolved = os.path.realpath(os.getcwd()) if base_dir is None else base_dir
            self._resolved[resolved] = resolved
            return resolved
        if directory.startswith("/"):
            return self._resolve_abs(directory)
        root = os.path.realpath(os.getcwd()) if base_dir is None else base_dir
        self._resolved[root] = root
        return self._resolve_abs(f"/{directory}" if root == "/" else f"{root}/{directory}")

    def _walk_config(self, start: str) -> TsPathConfig | None:
        visited: list[str] = []
        found: TsPathConfig | None = None
        candidate = start
        git_roots = self._git_roots
        while True:
            if candidate in self._cache:
                found = self._cache[candidate]
                break
            visited.append(candidate)
            found = dir_ts_config(candidate)
            if found is not None:
                break
            has_git = (
                git_roots[candidate] == candidate
                if git_roots is not None and candidate in git_roots
                else os.path.exists(f"{candidate}/.git")
            )
            if has_git:
                break
            parent = os.path.dirname(candidate)
            if parent == candidate:
                break
            candidate = parent
        for directory_path in visited:
            self._cache[directory_path] = found
        return found

    def find(self, directory: str, *, base_dir: str | None = None) -> TsPathConfig | None:
        with self._lock:
            start = self._resolve_dir(directory, base_dir)
            return self._cache[start] if start in self._cache else self._walk_config(start)


class _TsConfigSession:
    def __init__(self) -> None:
        self._lock = threading.RLock()
        self._active = 0
        self._lookup: TsConfigLookup | None = None

    def enter(self, git_roots: dict[str, str | None] | None = None) -> None:
        with self._lock:
            self._active += 1
            if self._lookup is None:
                self._lookup = TsConfigLookup(git_roots)

    def exit(self) -> None:
        with self._lock:
            self._active = max(0, self._active - 1)
            if self._active == 0:
                self._lookup = None

    def lookup(self) -> TsConfigLookup:
        with self._lock:
            return self._lookup if self._active and self._lookup is not None else TsConfigLookup()


_TSCONFIG_SESSION = _TsConfigSession()


def enter_tsconfig_cache(git_roots: dict[str, str | None] | None = None) -> None:
    _TSCONFIG_SESSION.enter(git_roots)


def exit_tsconfig_cache() -> None:
    _TSCONFIG_SESSION.exit()


def active_tsconfig_lookup() -> TsConfigLookup:
    return _TSCONFIG_SESSION.lookup()


def find_ts_config(directory: str) -> TsPathConfig | None:
    return _TSCONFIG_SESSION.lookup().find(directory)


def _rule_targets(specifier: str, rule: TsPathRule) -> Iterator[str]:
    if not rule.has_wildcard:
        return (
            iter(norm_path(rule.base_dir, target) for target in rule.targets) if specifier == rule.prefix else iter(())
        )
    rprefix, rsuffix = rule.prefix, rule.suffix
    if not (
        specifier.startswith(rprefix)
        and (not rsuffix or specifier.endswith(rsuffix))
        and len(specifier) >= len(rprefix) + len(rsuffix)
    ):
        return iter(())
    matched = specifier[len(rprefix) : len(specifier) - len(rsuffix) if rsuffix else None]
    return iter(norm_path(rule.base_dir, target.replace("*", matched, 1)) for target in rule.targets)


def alias_targets(specifier: str, config: TsPathConfig, current: str | None = None) -> Iterator[str]:
    cwd = os.path.realpath(os.getcwd()) if current is None else current
    prefix = cwd.rstrip("/") + "/"
    for rule in config.rules:
        for resolved in _rule_targets(specifier, rule):
            yield "." if resolved == cwd else resolved.removeprefix(prefix)
    for base_dir in config.base_dirs:
        resolved = norm_path(base_dir, specifier)
        yield "." if resolved == cwd else resolved.removeprefix(prefix)


__all__ = [
    "TsConfigLookup",
    "TsPathConfig",
    "TsPathRule",
    "active_tsconfig_lookup",
    "alias_targets",
    "enter_tsconfig_cache",
    "exit_tsconfig_cache",
    "find_ts_config",
]
