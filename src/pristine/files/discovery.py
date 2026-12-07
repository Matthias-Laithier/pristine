import glob
import os
import re
import stat
from collections.abc import Callable, Sequence
from pathlib import Path

from pristine.files.path_roles import CACHE_DIRECTORIES, VENDORED_DIRECTORIES, is_cache, is_vendored
from pristine.files.paths import PathResolver, discovered_file_stats, discovery_resolver
from pristine.services.git import UNIGNORED_FILES, changed_files, changed_line_ranges, ls_files, repository_root

IGNORED_DIRECTORY_NAMES = VENDORED_DIRECTORIES | CACHE_DIRECTORIES


def _listed_file(probe: str, shown: str, stats: dict[str, os.stat_result] | None, *, resolve: bool) -> str | None:
    try:
        metadata = os.lstat(probe)
    except OSError:
        return None
    mode = metadata.st_mode
    if stat.S_ISREG(mode):
        if stats is not None:
            stats[shown] = metadata
        return shown
    if stat.S_ISLNK(mode) and os.path.isfile(probe):
        return os.path.realpath(shown) if resolve else shown
    return None


def _listed_file_strings(
    directory: Path, targets: Sequence[str] = (), *, resolver: PathResolver | None = None, current: str = ""
) -> list[str] | None:
    names = ls_files(directory, *UNIGNORED_FILES, paths=targets)
    if names is None:
        return None
    root = os.fspath(directory).rstrip("/") + "/"
    relative_probe = os.fspath(directory) == current
    prefixes, stats = dict[str, str](), discovered_file_stats()
    files: list[str] = []
    for name in names:
        parent, _, basename = name.rpartition("/")
        prefix = prefixes.get(parent)
        if prefix is None:
            prefix = prefixes[parent] = _listed_prefix(root, parent, resolver)
        if not prefix:
            continue
        shown = prefix + basename if resolver is not None else root + name
        probe = name if relative_probe else root + name
        if (file := _listed_file(probe, shown, stats, resolve=resolver is not None)) is not None:
            files.append(file)
    return files


def _listed_prefix(root: str, parent: str, resolver: PathResolver | None) -> str:
    if not IGNORED_DIRECTORY_NAMES.isdisjoint(parent.split("/")):
        return ""
    base = root + parent if parent else root.rstrip("/") or "/"
    return (base if resolver is None else resolver.resolve_dir(base)).rstrip("/") + "/"


def _scan_directory(base: str, files: list[str], pending: list[str]) -> None:
    try:
        entries = list(os.scandir(base))
    except OSError:
        return
    for entry in entries:
        if entry.name.startswith("."):
            continue
        is_dir = entry.is_dir(follow_symlinks=False)
        if is_dir and entry.name not in IGNORED_DIRECTORY_NAMES:
            pending.append(entry.path)
        elif not is_dir and entry.is_file():
            files.append(entry.path)


def _walked_file_strings(directory: Path) -> list[str]:
    files: list[str] = []
    pending = [os.fspath(directory)]
    while pending:
        _scan_directory(pending.pop(), files, pending)
    return files


def walked_files(directory: Path) -> list[Path]:
    return list(map(Path, _walked_file_strings(directory)))


def expand(path: Path) -> list[Path]:
    if path.is_file():
        return [path]
    listed = _listed_file_strings(path) if path.is_dir() else []
    return walked_files(path) if listed is None else list(map(Path, listed))


def _partition_paths(paths: list[Path]) -> tuple[list[str], dict[Path, list[tuple[Path, str]]], list[Path]]:
    files: list[str] = []
    grouped: dict[Path, list[tuple[Path, str]]] = {}
    ungrouped: list[Path] = []
    for path in paths:
        if path.is_file():
            files.append(os.fspath(path))
            continue
        if not path.is_dir():
            continue
        resolved = path.resolve()
        root = repository_root(resolved)
        if root is None:
            ungrouped.append(path)
            continue
        rel = "." if resolved == root else resolved.relative_to(root).as_posix()
        grouped.setdefault(root, []).append((path, rel))
    return files, grouped, ungrouped


def _expand_all(paths: list[Path], current: str) -> list[str]:
    files, grouped, ungrouped = _partition_paths(paths)
    resolver = discovery_resolver(current)
    resolved: list[str] = []
    for root, entries in grouped.items():
        targets = () if any(rel == "." for _, rel in entries) else tuple(dict.fromkeys(rel for _, rel in entries))
        listed = _listed_file_strings(root, targets, resolver=resolver, current=current)
        if listed is not None:
            resolved.extend(listed)
            continue
        ungrouped.extend(path for path, _ in entries)
    files.extend(file for directory in ungrouped for file in _walked_file_strings(directory))
    resolved.extend(_resolved_paths(files, current, resolver))
    return resolved


def relative_to(resolved: str, current: str) -> str:
    return "." if resolved == current else resolved.removeprefix(current.rstrip("/") + "/")


def display_path(path: Path) -> str:
    return relative_to(path.resolve().as_posix(), os.getcwd())


def display_paths(files: Sequence[str | Path]) -> list[str]:
    current = os.getcwd()
    return [relative_to(path, current) for path in _resolved_paths(files, current, PathResolver())]


def _resolved_paths(files: Sequence[str | Path], current: str, resolver: PathResolver) -> list[str]:
    stats = discovered_file_stats()
    return [resolver.resolve(os.path.join(current, file), stats=stats) for file in files]


def exclude_matcher(patterns: Sequence[str]) -> Callable[[str], bool]:
    cleaned = [stripped for pattern in patterns if (stripped := pattern.rstrip("/"))]
    if not cleaned:
        return lambda _path: False
    variants = (variant for pattern in cleaned for variant in (pattern, f"{pattern}/**"))
    compiled = re.compile(
        "|".join(glob.translate(variant, recursive=True, include_hidden=True, seps="/") for variant in variants)
    )
    return lambda shown_path: compiled.fullmatch(shown_path) is not None


def is_excluded(shown_path: str, patterns: Sequence[str]) -> bool:
    return exclude_matcher(patterns)(shown_path)


def missing_paths(paths: list[Path]) -> tuple[str, ...]:
    return tuple(display_path(path) for path in paths if not path.is_file() and not path.is_dir())


def discover_files(paths: list[Path], excludes: list[str]) -> list[str]:
    current = os.getcwd()
    prefix = current.rstrip("/") + "/"
    shown = {"." if file == current else file.removeprefix(prefix) for file in _expand_all(paths, current)}
    matched = exclude_matcher(excludes)
    return sorted(path for path in shown if not matched(path)) if excludes else sorted(shown)


def discover_changed_files(paths: list[Path], excludes: list[str], base: str | None) -> list[str] | None:
    anchor = next((path if path.is_dir() else path.parent for path in paths if path.exists()), Path("."))
    changed = changed_files(anchor, base)
    if changed is None:
        return None
    root = repository_root(anchor)
    kept = []
    for file in changed:
        rel = file.relative_to(root) if root is not None and file.is_relative_to(root) else file
        if not is_vendored(rel) and not is_cache(rel):
            kept.append(file)
    matched = exclude_matcher(excludes)
    shown = {path for path in display_paths(kept) if not matched(path)}
    if paths:
        shown &= set(discover_files(paths, excludes))
    return sorted(shown)


def discover_changed_lines(paths: list[Path], base: str | None) -> dict[str, set[int] | None] | None:
    anchor = next((path if path.is_dir() else path.parent for path in paths if path.exists()), Path("."))
    raw = changed_line_ranges(anchor, base)
    if raw is None:
        return None
    files = list(raw)
    return dict(zip(display_paths(files), raw.values(), strict=True))
