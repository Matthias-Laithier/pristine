import os
import stat
from pathlib import Path

from pristine.imports.repository.session import GRAPH_SESSION, RootCaches

GIT_ENTRY = ".git"
PROJECT_MARKERS = ("pristine.toml", "pyproject.toml", "package.json", "Makefile", "Cargo.toml", "go.mod")


def _norm_dir(directory: str) -> str:
    if not directory or directory == ".":
        return "."
    if "//" in directory or "/./" in directory or "/../" in directory or directory.endswith(("/", "/.", "/..")):
        return os.path.normpath(directory)
    return directory


def _parent_dir(directory: str) -> str:
    if directory in ("", ".", "/"):
        return directory
    parent = os.path.dirname(directory)
    return parent if parent else "."


def _join_entry(directory: str, name: str) -> str:
    if directory == "/":
        return f"/{name}"
    return name if directory in ("", ".") else f"{directory}/{name}"


def _git_root_str(directory: str, caches: RootCaches | None) -> str | None:
    cur = _norm_dir(directory)
    visited: list[str] = []
    found: str | None = None
    while True:
        if caches is not None and cur in caches.git_roots:
            found = caches.git_roots[cur]
            break
        visited.append(cur)
        if os.path.exists(_join_entry(cur, GIT_ENTRY)):
            found = cur
            break
        parent = _parent_dir(cur)
        if parent == cur:
            break
        cur = parent
    if caches is not None:
        for item in visited:
            caches.git_roots[item] = found
    return found


def _has_project_marker(directory: str, caches: RootCaches | None) -> bool:
    if caches is not None and directory in caches.markers:
        return caches.markers[directory]
    found = any(os.path.isfile(_join_entry(directory, marker)) for marker in PROJECT_MARKERS)
    if caches is not None:
        caches.markers[directory] = found
    return found


def repository_root(directory: Path) -> Path | None:
    found = _git_root_str(directory.as_posix(), GRAPH_SESSION.root_caches())
    return None if found is None else Path(found)


def _outermost_marker_root(start: str, git_root: str, caches: RootCaches | None) -> Path:
    outermost: str | None = None
    cur = start
    while cur != git_root:
        if _has_project_marker(cur, caches):
            outermost = cur
        parent = _parent_dir(cur)
        if parent == cur:
            break
        cur = parent
    return Path(outermost or git_root)


def project_scope_root_str(directory: str) -> Path | None:
    caches = GRAPH_SESSION.root_caches()
    start = _norm_dir(directory)
    if caches is not None and start in caches.scope_roots:
        return caches.scope_roots[start]
    git_root = _git_root_str(start, caches)
    if git_root is None:
        result: Path | None = None
    elif _has_project_marker(git_root, caches):
        cached = caches.scope_roots.get(git_root) if caches is not None else None
        result = cached if cached is not None else Path(git_root)
        if caches is not None and cached is None:
            caches.scope_roots[git_root] = result
    else:
        result = _outermost_marker_root(start, git_root, caches)
    if caches is not None:
        caches.scope_roots[start] = result
    return result


def project_scope_root(directory: Path) -> Path | None:
    return project_scope_root_str(directory.as_posix())


def _resolved_parent(path: str, caches: RootCaches | None) -> str:
    stats = GRAPH_SESSION.file_stats()
    is_regular = stats.get(path) is not None
    if not is_regular:
        try:
            is_regular = not stat.S_ISLNK(os.lstat(path).st_mode)
        except OSError:
            is_regular = False
    if not is_regular:
        return os.path.dirname(os.path.realpath(path))
    parent = os.path.dirname(path) or "."
    if caches is not None and parent in caches.real_dirs:
        return caches.real_dirs[parent]
    resolved = os.path.realpath(parent)
    if caches is not None:
        caches.real_dirs[parent] = resolved
    return resolved


def _is_manifest_boundary(cur: str, parent: str, manifests: tuple[str, ...]) -> bool:
    return (
        parent == cur
        or any(os.path.isfile(_join_entry(cur, name)) for name in manifests)
        or os.path.exists(_join_entry(cur, GIT_ENTRY))
    )


def _manifest_root_str(directory: str, manifests: tuple[str, ...], caches: RootCaches | None) -> str:
    cur, visited = _norm_dir(directory), list[str]()
    while True:
        if caches is not None and (cur, manifests) in caches.manifest_roots:
            found = caches.manifest_roots[(cur, manifests)]
            break
        visited.append(cur)
        parent = _parent_dir(cur)
        if _is_manifest_boundary(cur, parent, manifests):
            found = cur
            break
        cur = parent
    if caches is not None:
        for item in visited:
            caches.manifest_roots[(item, manifests)] = found
    return found


def nearest_manifest_root(path: str, manifests: tuple[str, ...] = ("pyproject.toml",)) -> str:
    caches = GRAPH_SESSION.root_caches()
    return _manifest_root_str(_resolved_parent(path, caches), manifests, caches)
