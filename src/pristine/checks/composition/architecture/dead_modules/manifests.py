import os
from itertools import chain
from pathlib import Path

from pristine.files.discovery import IGNORED_DIRECTORY_NAMES, relative_to
from pristine.imports.edges import SourceFile
from pristine.imports.repository.roots import project_scope_root, repository_root
from pristine.services.git import UNIGNORED_FILES, ls_files

MANIFEST_NAMES = frozenset({"pyproject.toml", "package.json", "index.html"})
MANIFEST_ENDINGS = ("pyproject.toml", "package.json", "index.html")


def _walk_ancestors(start: Path, stop: Path, current: str, found: dict[Path, str]) -> None:
    cur = start
    while cur not in found:
        found[cur] = "" if (rel := relative_to(cur.as_posix(), current)) == "." else rel
        if cur in {stop, cur.parent} or not cur.is_relative_to(stop):
            break
        cur = cur.parent


def _collect_ancestors(paths: list[str], sources: dict[str, SourceFile]) -> tuple[set[str], set[str]]:
    rel_dirs, ext_dirs, prev = {""}, set[str](), ""
    for path in chain(paths, sources):
        if (slash := path.rfind("/")) <= 0:
            ext_dirs.update(("/",) if slash == 0 else ())
            continue
        if (cur := path[:slash]) == prev or cur in rel_dirs:
            continue
        prev = cur
        if cur[0] == "/" or ".." in cur.split("/"):
            ext_dirs.add(cur)
            continue
        while cur and cur not in rel_dirs:
            rel_dirs.add(cur)
            cur = cur[:s] if (s := cur.rfind("/")) > 0 else ""
    return rel_dirs, ext_dirs


def _git_manifest_entries(
    repo_root: Path, current: str, current_path: Path, rel_dirs: set[str], above: dict[Path, str]
) -> list[tuple[Path, str, str]] | None:
    raw_files = ls_files(repo_root, *UNIGNORED_FILES)
    if raw_files is None or not raw_files:
        return None
    listed, resolved_root = repo_root.as_posix(), repo_root.resolve().as_posix()
    same_root, prefix, entries = resolved_root == current, current.rstrip("/") + "/", list[tuple[Path, str, str]]()
    use_rel = same_root and listed == current
    for raw in raw_files:
        if not raw.endswith(MANIFEST_ENDINGS):
            continue
        slash = raw.rfind("/")
        if (name := raw[slash + 1 :]) not in MANIFEST_NAMES:
            continue
        if slash >= 0 and not IGNORED_DIRECTORY_NAMES.isdisjoint(raw[:slash].split("/")):
            continue
        if not os.path.isfile(raw if use_rel else f"{listed}/{raw}"):
            continue
        mf = raw if same_root else ("." if (r := f"{resolved_root}/{raw}") == current else r.removeprefix(prefix))
        mdir = "" if (ms := mf.rfind("/")) < 0 else ("/" if ms == 0 else mf[:ms])
        if mdir in rel_dirs:
            entries.append((current_path / mf, name, mdir))
        elif mdir.startswith("/") and (mp := Path(mdir)) in above:
            entries.append((Path(mf), name, above[mp]))
    return entries


def discover_manifest_entries(paths: list[str], sources: dict[str, SourceFile]) -> list[tuple[Path, str, str]]:
    current = os.path.realpath(os.getcwd())
    current_path, (rel_dirs, ext_dirs) = Path(current), _collect_ancestors(paths, sources)
    repo_root = repository_root(current_path)
    scope = project_scope_root(current_path) or repo_root
    above: dict[Path, str] = {}
    _walk_ancestors(current_path, scope.resolve() if scope is not None else current_path, current, above)
    if repo_root is not None and not ext_dirs:
        git_entries = _git_manifest_entries(repo_root, current, current_path, rel_dirs, above)
        if git_entries is not None:
            return git_entries
    for ext in sorted(ext_dirs):
        start = Path(ext).resolve()
        sc = project_scope_root(start) or repository_root(start)
        _walk_ancestors(start, sc.resolve() if sc is not None else current_path, current, above)
    for rel in rel_dirs:
        above.setdefault(current_path / rel if rel else current_path, rel)
    return [(d / name, name, rel) for d, rel in above.items() for name in MANIFEST_NAMES]
