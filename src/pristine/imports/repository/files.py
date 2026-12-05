import os
import stat
from pathlib import Path

from pristine.contract import ContractError, contract_relative, load_contract
from pristine.files.discovery import IGNORED_DIRECTORY_NAMES, exclude_matcher
from pristine.imports.repository.roots import project_scope_root
from pristine.imports.repository.session import GRAPH_SESSION
from pristine.services.git import UNIGNORED_FILES, ls_files

type StatMap = dict[str, os.stat_result | None]


def is_kept(name: str) -> bool:
    return "/" not in name or IGNORED_DIRECTORY_NAMES.isdisjoint(name.split("/")[:-1])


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


def _list_repository_files(root: Path, current: str, stats: StatMap | None = None) -> tuple[str, ...]:
    listed, resolved_root = root.as_posix(), root.resolve().as_posix()
    same_root = resolved_root == current
    use_rel_stat = same_root and listed == current
    prefix = current.rstrip("/") + "/"
    kept_dirs: dict[str, bool] = {}
    out: list[str] = []
    for name in ls_files(root, *UNIGNORED_FILES) or ():
        if not _is_dir_kept(name, kept_dirs):
            continue
        ok, meta = _probe_file(name if use_rel_stat else f"{listed}/{name}")
        if not ok:
            continue
        rel = name if same_root else _rel_path(name, resolved_root, current, prefix)
        out.append(rel)
        if stats is not None:
            stats[rel] = meta
    return tuple(out)


def repository_files(root: Path, current: str) -> tuple[str, ...]:
    return GRAPH_SESSION.cached_files(root, current, lambda: _list_repository_files(root, current))


def _contract_excludes(paths: list[str]) -> tuple[list[str], str | None]:
    anchor = next((Path(path) for path in paths if Path(path).exists()), Path("."))
    try:
        contract = load_contract(anchor)
    except ContractError:
        return [], None
    return list(contract.exclude), contract.root_dir


def expand_repository_files(paths: list[str], *, capture_stats: bool) -> tuple[list[str], StatMap]:
    current = os.path.realpath(os.getcwd())
    directories = {os.path.dirname(os.path.join(current, path)) for path in paths}
    roots = {project_scope_root(Path(directory)) for directory in directories}
    stats: StatMap = {}
    expanded: list[str] = []
    for root in roots:
        if root is None:
            continue
        files = (
            GRAPH_SESSION.cached_files(root, current, lambda r=root: _list_repository_files(r, current, stats))
            if capture_stats
            else repository_files(root, current)
        )
        expanded.extend(files)
    excludes, root_dir = _contract_excludes(paths)
    if excludes:
        matched = exclude_matcher(excludes)
        expanded = [
            file for file in expanded if not matched(file if root_dir is None else contract_relative(file, root_dir))
        ]
    return sorted({*paths, *expanded}), stats


def with_repository_files(paths: list[str]) -> list[str]:
    return expand_repository_files(paths, capture_stats=False)[0]
