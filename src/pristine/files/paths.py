import os
import stat
from collections.abc import Generator
from contextlib import contextmanager
from contextvars import ContextVar

_FRESH_STATS: ContextVar[dict[str, os.stat_result] | None] = ContextVar("fresh_file_stats", default=None)


@contextmanager
def fresh_file_stats() -> Generator[None]:
    token = _FRESH_STATS.set({})
    try:
        yield
    finally:
        _FRESH_STATS.reset(token)


def discovered_file_stats() -> dict[str, os.stat_result] | None:
    return _FRESH_STATS.get()


def _resolve_child(directory: str, name: str) -> str:
    if name == "..":
        return os.path.dirname(directory)
    if not name or name == ".":
        return directory
    candidate = os.path.join(directory, name)
    return os.path.realpath(candidate) if os.path.islink(candidate) else candidate


class PathResolver:
    def __init__(self, *, cache_ancestors: bool = False) -> None:
        self.directories: dict[str, str] = {}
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
            parent, name = os.path.split(directory)
            if parent == directory:
                real = self.directories[directory] = os.path.realpath(directory)
                break
            pending.append((directory, name))
            directory = parent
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
