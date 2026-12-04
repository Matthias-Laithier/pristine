import os
import threading
from collections.abc import Iterator
from pathlib import Path

from pristine.imports.script_imports.tsconfig_loader import TsPathConfig, TsPathRule, dir_ts_config, norm_path


class TsConfigLookup:
    def __init__(self) -> None:
        self._lock = threading.RLock()
        self._cache: dict[Path, TsPathConfig | None] = {}

    def _walk_config(self, start: Path) -> TsPathConfig | None:
        visited: list[Path] = []
        found: TsPathConfig | None = None
        for candidate in (start, *start.parents):
            if candidate in self._cache:
                found = self._cache[candidate]
                break
            visited.append(candidate)
            found = dir_ts_config(candidate)
            if found is not None or os.path.exists(f"{candidate}/.git"):
                break
        for directory_path in visited:
            self._cache[directory_path] = found
        return found

    def find(self, directory: str) -> TsPathConfig | None:
        start = Path(directory or ".").resolve()
        with self._lock:
            return self._cache[start] if start in self._cache else self._walk_config(start)


class _TsConfigSession:
    def __init__(self) -> None:
        self._lock = threading.RLock()
        self._active = 0
        self._lookup: TsConfigLookup | None = None

    def enter(self) -> None:
        with self._lock:
            self._active += 1
            if self._lookup is None:
                self._lookup = TsConfigLookup()

    def exit(self) -> None:
        with self._lock:
            self._active = max(0, self._active - 1)
            if self._active == 0:
                self._lookup = None

    def lookup(self) -> TsConfigLookup:
        with self._lock:
            return self._lookup if self._active and self._lookup is not None else TsConfigLookup()


_TSCONFIG_SESSION = _TsConfigSession()


def enter_tsconfig_cache() -> None:
    _TSCONFIG_SESSION.enter()


def exit_tsconfig_cache() -> None:
    _TSCONFIG_SESSION.exit()


def active_tsconfig_lookup() -> TsConfigLookup:
    return _TSCONFIG_SESSION.lookup()


def find_ts_config(directory: str) -> TsPathConfig | None:
    return _TSCONFIG_SESSION.lookup().find(directory)


def _match_rule(specifier: str, rule: TsPathRule) -> Iterator[str]:
    if "*" not in rule.pattern:
        return (
            iter(norm_path(rule.base_dir, target) for target in rule.targets) if specifier == rule.pattern else iter(())
        )
    prefix, suffix = rule.pattern.split("*", 1)
    if not (
        specifier.startswith(prefix) and specifier.endswith(suffix) and len(specifier) >= len(prefix) + len(suffix)
    ):
        return iter(())
    matched = specifier[len(prefix) : len(specifier) - len(suffix) if suffix else None]
    return iter(norm_path(rule.base_dir, target.replace("*", matched, 1)) for target in rule.targets)


def alias_targets(specifier: str, config: TsPathConfig, current: str | None = None) -> Iterator[str]:
    cwd = os.path.realpath(os.getcwd()) if current is None else current
    prefix = cwd.rstrip("/") + "/"
    for rule in config.rules:
        for resolved in _match_rule(specifier, rule):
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
