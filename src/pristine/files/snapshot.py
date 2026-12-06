import hashlib
import marshal
import os
import stat
import time
from collections.abc import Callable
from dataclasses import dataclass
from pathlib import Path
from struct import Struct

from pristine.files.paths import PathResolver, discovered_file_stats, discovery_resolver
from pristine.services.git import GIT_ENTRY, UNIGNORED_FILES, ls_files

CONFIG_NAMES = (".pristine.toml", "pristine.toml", "pyproject.toml", "package.json", "tsconfig.json")
MISSING = ("missing",)
_REGULAR_STAMP = Struct(">IQQqqq")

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
        parent = directory.rpartition("/")[0] or "/"
        if os.path.exists(f"{directory.rstrip('/')}/{GIT_ENTRY}"):
            roots[directory] = directory
        elif parent == directory:
            roots[directory] = None
        else:
            directory = parent
    root = roots[directory]
    roots.update(dict.fromkeys(pending, root))
    return root


def _roots(cwd: str, files: list[str], resolver: PathResolver) -> set[str] | None:
    roots: dict[str, str | None] = {}
    directories = {file.rpartition("/")[0] or "/" for file in files}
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


def _hash_rows(update: Callable[[bytes], None], paths: set[str], known: dict[str, os.stat_result]) -> int:
    latest = 0
    pack = _REGULAR_STAMP.pack
    for path in sorted(paths):
        meta = known.get(path) or _snapshot_metadata(path)
        if meta is None:
            update(b"X" + marshal.dumps((path, MISSING), 2))
            continue
        if not stat.S_ISREG(meta.st_mode):
            stamp, changed = path_stamp(path, meta)
            update(b"X" + marshal.dumps((path, stamp), 2))
        else:
            modified, changed = meta.st_mtime_ns, meta.st_ctime_ns
            update(
                b"F"
                + path.encode("utf-8", "surrogatepass")
                + b"\0"
                + pack(meta.st_mode, meta.st_dev, meta.st_ino, meta.st_size, modified, changed)
            )
            changed = max(modified, changed)
        latest = max(changed, latest)
    return latest


def _snapshot_metadata(path: str) -> os.stat_result | None:
    try:
        return os.lstat(path)
    except FileNotFoundError, NotADirectoryError:
        return None


def repo_snapshot(cwd: str, files: list[str], check_ids: tuple[str, ...], *, fresh: bool) -> RepoSnapshot | None:
    started_ns = time.time_ns()
    prefix = cwd.rstrip("/") + "/"
    absolute = [file if file.startswith("/") else prefix + file for file in files]
    resolver = PathResolver(cache_ancestors=True) if fresh else discovery_resolver(cwd)
    roots = _roots(cwd, absolute, resolver)
    if roots is None or not roots or (paths := _snapshot_paths(roots, cwd)) is None:
        return None
    extra_paths = set(absolute) - paths
    known = {} if fresh else (discovered_file_stats() or {})
    repository = hashlib.sha256(marshal.dumps((cwd, sorted(roots)), 2))
    try:
        latest = _hash_rows(repository.update, paths, known)
        repository_key = repository.hexdigest()
        repository.update(marshal.dumps((check_ids, files), 2))
        extra_latest = _hash_rows(repository.update, extra_paths, known)
    except OSError:
        return None
    return RepoSnapshot(
        repository.hexdigest(), max(latest, extra_latest), paths | extra_paths, repository_key, started_ns
    )
