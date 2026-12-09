import os
import stat
from collections.abc import Generator
from contextlib import contextmanager
from contextvars import ContextVar
from pathlib import PurePosixPath

_FRESH_STATS: ContextVar[dict[str, os.stat_result] | None] = ContextVar("fresh_file_stats", default=None)
_RESOLVER: ContextVar[tuple[str, PathResolver] | None] = ContextVar("path_resolver", default=None)


def is_ancestor(first: str, second: str) -> bool:
    if "//" in first or "//" in second or first.startswith("./") or second.startswith("./"):
        first_parts, second_parts = PurePosixPath(first).parts, PurePosixPath(second).parts
        return len(first_parts) < len(second_parts) and second_parts[: len(first_parts)] == first_parts
    a = "/" if first == "/" else first.rstrip("/")
    b = "/" if second == "/" else second.rstrip("/")
    if a in {"", "."}:
        return b not in {"", "."}
    if a == "/":
        return len(b) > 1 and b[0] == "/"
    return len(b) > len(a) and b[len(a)] == "/" and b.startswith(a)


@contextmanager
def fresh_file_stats() -> Generator[None]:
    cwd = os.getcwd()
    stats = _FRESH_STATS.set({})
    resolver = _RESOLVER.set((cwd, PathResolver(cache_ancestors=True, canonical=cwd)))
    try:
        yield
    finally:
        _RESOLVER.reset(resolver)
        _FRESH_STATS.reset(stats)


def discovered_file_stats() -> dict[str, os.stat_result] | None:
    return _FRESH_STATS.get()


def discovery_resolver(cwd: str) -> PathResolver:
    captured = _RESOLVER.get()
    return captured[1] if captured is not None and captured[0] == cwd else PathResolver(cache_ancestors=True)


def _resolve_child(directory: str, name: str) -> str:
    if name == "..":
        return os.path.dirname(directory)
    if not name or name == ".":
        return directory
    candidate = f"{directory.rstrip('/')}/{name}"
    return os.path.realpath(candidate) if os.path.islink(candidate) else candidate


class PathResolver:
    def __init__(self, *, cache_ancestors: bool = False, canonical: str | None = None) -> None:
        self.directories = {} if canonical is None else {canonical: canonical}
        self.cache_ancestors = cache_ancestors

    def resolve_dir(self, directory: str) -> str:
        real = self.directories.get(directory)
        if real is not None:
            return real
        if not self.cache_ancestors:
            real = self.directories[directory] = os.path.realpath(directory)
            return real
        pending: list[tuple[str, str]] = []
        while real is None:
            parent, sep, name = directory.rpartition("/")
            if not name or not sep:
                real = self.directories[directory] = os.path.realpath(directory)
                break
            pending.append((directory, name))
            directory = parent or sep
            real = self.directories.get(directory)
        for path, name in reversed(pending):
            real = self.directories[path] = _resolve_child(real, name)
        return real

    def resolve(
        self, location: str, *, symlink: bool | None = None, stats: dict[str, os.stat_result] | None = None
    ) -> str:
        directory, separator, name = location.rpartition("/")
        base = self.resolve_dir(directory or separator)
        candidate = location if base == directory and directory != separator else os.path.join(base, name)
        if symlink is None:
            symlink = _is_link(candidate, stats)
        return os.path.realpath(candidate) if symlink else candidate


def _is_link(path: str, stats: dict[str, os.stat_result] | None) -> bool:
    if stats is None:
        return os.path.islink(path)
    try:
        metadata = os.lstat(path)
    except OSError, ValueError:
        return False
    if stat.S_ISREG(metadata.st_mode):
        stats[path] = metadata
    return stat.S_ISLNK(metadata.st_mode)
