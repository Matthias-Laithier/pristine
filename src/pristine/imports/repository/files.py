import os
import stat
from pathlib import Path

from pristine.contract.loading import contract_relative, load_contract
from pristine.contract.schema import ContractError
from pristine.files.discovery import IGNORED_DIRECTORY_NAMES, exclude_matcher
from pristine.files.paths import discovered_file_stats
from pristine.imports.repository.roots import project_scope_root_str
from pristine.imports.repository.session import GRAPH_SESSION, ExpandedFiles, ListedFiles, StatMap
from pristine.services.git import UNIGNORED_FILES, ls_files


def is_kept(name: str) -> bool:
    return "/" not in name or IGNORED_DIRECTORY_NAMES.isdisjoint(name.split("/")[:-1])


def path_suffix(path: str) -> str:
    dot = path.rfind(".")
    slash = path.rfind("/")
    if dot <= slash + 1:
        return ""
    return os.path.splitext(path)[1] if path[slash + 1] == "." else path[dot:]


def _rel_path(name: str, resolved_root: str, current: str, prefix: str) -> str:
    resolved = f"{resolved_root}/{name}"
    return "." if resolved == current else resolved.removeprefix(prefix)


def _is_dir_kept(name: str, kept_dirs: dict[str, bool]) -> bool:
    slash = name.rfind("/")
    if slash < 0:
        return True
    directory = name[:slash]
    if (allowed := kept_dirs.get(directory)) is None:
        allowed = IGNORED_DIRECTORY_NAMES.isdisjoint(directory.split("/"))
        kept_dirs[directory] = allowed
    return allowed


def _probe_file(probe: str) -> tuple[bool, os.stat_result | None]:
    try:
        meta = os.lstat(probe)
    except OSError:
        return False, None
    mode = meta.st_mode
    if stat.S_ISREG(mode):
        return True, meta
    return (True, None) if stat.S_ISLNK(mode) and os.path.isfile(probe) else (False, None)


def _list_repository_files(root: Path, current: str, suffixes: frozenset[str] | None) -> ListedFiles:
    listed, resolved_root = root.as_posix(), root.resolve().as_posix()
    same_root = resolved_root == current
    use_rel_stat = same_root and listed == current
    prefix = current.rstrip("/") + "/"
    known_stats = discovered_file_stats()
    kept_dirs: dict[str, bool] = {}
    out: list[str] = []
    stats: StatMap = {}
    for name in ls_files(root, *UNIGNORED_FILES) or ():
        if (suffixes is not None and path_suffix(name) not in suffixes) or not _is_dir_kept(name, kept_dirs):
            continue
        if known_stats is not None and (meta := known_stats.get(abs_path := f"{resolved_root}/{name}")) is not None:
            rel = name if same_root else ("." if abs_path == current else abs_path.removeprefix(prefix))
            out.append(rel)
            stats[rel] = meta
            continue
        rel = name if same_root else _rel_path(name, resolved_root, current, prefix)
        ok, meta = _probe_file(name if use_rel_stat else f"{listed}/{name}")
        if not ok:
            continue
        out.append(rel)
        stats[rel] = meta
    return tuple(out), stats


def _repository_listing(root: Path, current: str, suffixes: frozenset[str] | None) -> ListedFiles:
    def load() -> ListedFiles:
        all_files = GRAPH_SESSION.listed_files(root, current)
        if all_files is None or suffixes is None:
            return _list_repository_files(root, current, suffixes)
        files = tuple(path for path in all_files[0] if path_suffix(path) in suffixes)
        return files, {path: all_files[1][path] for path in files}

    return GRAPH_SESSION.cached_files(root, current, suffixes, load)


def repository_files(root: Path, current: str) -> tuple[str, ...]:
    return _repository_listing(root, current, None)[0]


def _contract_excludes(paths: list[str]) -> tuple[list[str], str | None]:
    anchor = next((Path(path) for path in paths if Path(path).exists()), Path("."))
    try:
        contract = load_contract(anchor)
    except ContractError:
        return [], None
    return list(contract.exclude), contract.root_dir


def _unique_directories(paths: list[str], current: str) -> set[str]:
    rel_dirs: set[str] = set()
    for path in paths:
        slash = path.rfind("/")
        if slash > 0:
            rel_dirs.add(path[:slash])
        elif slash == 0:
            rel_dirs.add("/")
        else:
            rel_dirs.add("")
    base = current.rstrip("/")
    return {current if not d else (d if d[0] == "/" else f"{base}/{d}") for d in rel_dirs}


def _expand_uncached(paths: list[str], current: str, suffixes: frozenset[str] | None) -> ExpandedFiles:
    roots = {project_scope_root_str(directory) for directory in _unique_directories(paths, current)}
    stats: StatMap = {}
    expanded: list[str] = []
    for root in roots:
        if root is None:
            continue
        files, root_stats = _repository_listing(root, current, suffixes)
        expanded.extend(files)
        if not stats:
            stats = dict(root_stats) if len(roots) > 1 else root_stats
        else:
            stats.update(root_stats)
    excludes, root_dir = _contract_excludes(paths)
    if excludes:
        matched = exclude_matcher(excludes)
        expanded = [
            file for file in expanded if not matched(file if root_dir is None else contract_relative(file, root_dir))
        ]
    checked = paths if suffixes is None else [path for path in paths if path_suffix(path) in suffixes]
    return sorted({*checked, *expanded}), stats


def expand_repository_files(
    paths: list[str], *, capture_stats: bool, suffixes: frozenset[str] | None = None
) -> tuple[list[str], StatMap]:
    current = os.path.realpath(os.getcwd())
    expanded, stats = GRAPH_SESSION.cached_expanded(
        current, tuple(paths), suffixes, lambda: _expand_uncached(paths, current, suffixes)
    )
    return list(expanded), (stats if capture_stats else {})


def with_repository_files(paths: list[str]) -> list[str]:
    return expand_repository_files(paths, capture_stats=False)[0]
