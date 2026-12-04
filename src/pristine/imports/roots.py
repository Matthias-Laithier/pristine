from functools import lru_cache
from pathlib import Path

GIT_ENTRY = ".git"
PROJECT_MARKERS = ("pristine.toml", "pyproject.toml", "package.json", "Makefile", "Cargo.toml", "go.mod")


@lru_cache(maxsize=512)
def repository_root(directory: Path) -> Path | None:
    if (directory / GIT_ENTRY).exists():
        return directory
    return None if directory.parent == directory else repository_root(directory.parent)


def _has_project_marker(directory: Path) -> bool:
    return any((directory / marker).is_file() for marker in PROJECT_MARKERS)


@lru_cache(maxsize=512)
def project_scope_root(directory: Path) -> Path | None:
    git_root = repository_root(directory)
    if git_root is None or _has_project_marker(git_root):
        return git_root
    outermost: Path | None = None
    current = directory
    while current not in {git_root, current.parent}:
        if _has_project_marker(current):
            outermost = current
        current = current.parent
    return outermost or git_root


@lru_cache(maxsize=512)
def _manifest_root_for_dir(directory: Path, manifests: tuple[str, ...]) -> str:
    if any((directory / name).is_file() for name in manifests):
        return directory.as_posix()
    if (directory / GIT_ENTRY).exists() or directory.parent == directory:
        return directory.as_posix()
    return _manifest_root_for_dir(directory.parent, manifests)


def nearest_manifest_root(path: str, manifests: tuple[str, ...] = ("pyproject.toml",)) -> str:
    return _manifest_root_for_dir(Path(path).resolve().parent, manifests)
