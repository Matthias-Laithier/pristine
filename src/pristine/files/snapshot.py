import hashlib
import json
import os
import stat
import time
from dataclasses import dataclass
from pathlib import Path

from pristine.files.paths import PathResolver, discovered_file_stats
from pristine.services.git import GIT_ENTRY, UNIGNORED_FILES, ls_files

CONFIG_NAMES = (".pristine.toml", "pristine.toml", "pyproject.toml", "package.json", "tsconfig.json")
MISSING = ("missing",)

type Stamp = tuple[str | int, ...]


def _metadata_stamp(meta: os.stat_result) -> tuple[int, ...]:
    if stat.S_ISDIR(meta.st_mode):
        return (meta.st_mode, meta.st_dev, meta.st_ino)
    return meta.st_mode, meta.st_dev, meta.st_ino, meta.st_size, meta.st_mtime_ns, meta.st_ctime_ns


def path_stamp(path: str, metadata: os.stat_result | None = None) -> tuple[Stamp, int]:
    try:
        meta = os.lstat(path) if metadata is None else metadata
    except FileNotFoundError, NotADirectoryError:
        return MISSING, 0
    stamp = _metadata_stamp(meta)
    latest = 0 if stat.S_ISDIR(meta.st_mode) else max(meta.st_mtime_ns, meta.st_ctime_ns)
    if not stat.S_ISLNK(meta.st_mode):
        return stamp, latest
    target = os.stat(path)
    return (*stamp, os.path.realpath(path), *_metadata_stamp(target)), max(
        latest, target.st_mtime_ns, target.st_ctime_ns
    )


def _git_root(directory: str, roots: dict[str, str | None]) -> str | None:
    pending: list[str] = []
    while directory not in roots:
        pending.append(directory)
        parent = os.path.dirname(directory)
        if os.path.exists(os.path.join(directory, GIT_ENTRY)):
            roots[directory] = directory
        elif parent == directory:
            roots[directory] = None
        else:
            directory = parent
    root = roots[directory]
    roots.update(dict.fromkeys(pending, root))
    return root


def _roots(cwd: str, files: list[str]) -> set[str] | None:
    resolver = PathResolver(cache_ancestors=True)
    roots: dict[str, str | None] = {}
    directories = {os.path.dirname(os.path.join(cwd, shown)) for shown in files}
    found = set[str]()
    for directory in directories:
        if (root := _git_root(resolver.resolve_dir(directory), roots)) is None:
            return None
        found.add(root)
    if (current := _git_root(cwd, roots)) is not None:
        found.add(current)
    return found


def _snapshot_paths(roots: set[str], cwd: str) -> set[str] | None:
    paths: set[str] = set()
    config_dirs = {Path(cwd), *Path(cwd).parents}
    for root in roots:
        names = ls_files(Path(root), *UNIGNORED_FILES)
        if names is None:
            return None
        prefix = root.rstrip("/") + "/"
        paths.update(prefix + name.rstrip("/") for name in names)
        config_dirs.update((Path(root), *Path(root).parents))
    paths.update(os.fspath(directory / name) for directory in config_dirs for name in CONFIG_NAMES)
    return paths


@dataclass(frozen=True, slots=True)
class RepoSnapshot:
    key: str
    latest_ns: int
    paths: set[str]
    repository_key: str
    started_ns: int


def _rows(paths: set[str], known: dict[str, os.stat_result] | None) -> tuple[list[tuple[str, Stamp]], int]:
    rows, latest = list[tuple[str, Stamp]](), 0
    for path in sorted(paths):
        stamp, changed = path_stamp(path, known.get(path) if known is not None else None)
        rows.append((path, stamp))
        latest = max(changed, latest)
    return rows, latest


def repo_snapshot(cwd: str, files: list[str], check_ids: tuple[str, ...], *, fresh: bool) -> RepoSnapshot | None:
    started_ns = time.time_ns()
    roots = _roots(cwd, files)
    if roots is None or not roots or (paths := _snapshot_paths(roots, cwd)) is None:
        return None
    extra_paths = {os.path.join(cwd, file) for file in files} - paths
    known = None if fresh else discovered_file_stats()
    try:
        rows, latest = _rows(paths, known)
        extra, extra_latest = _rows(extra_paths, known)
    except OSError:
        return None
    repository = hashlib.sha256(json.dumps((cwd, sorted(roots), rows), separators=(",", ":")).encode())
    repository_key = repository.hexdigest()
    repository.update(json.dumps((check_ids, files, extra), separators=(",", ":")).encode())
    return RepoSnapshot(
        repository.hexdigest(), max(latest, extra_latest), paths | extra_paths, repository_key, started_ns
    )
