import os
import stat
from functools import lru_cache
from pathlib import Path, PurePosixPath
lazy import tomllib

from pristine.contract.schema import ContractError, RepoContract, parse_contract
from pristine.files.discovery import relative_to
from pristine.services.git import repository_root

CONTRACT_FILE = "pristine.toml"
PYPROJECT_FILE = "pyproject.toml"
_EMPTY_CONTRACT = RepoContract()

type _FileStamp = tuple[int, int, int, int, int]


def _search_directories(start: Path) -> list[Path]:
    resolved = start.resolve()
    directory = resolved if resolved.is_dir() else resolved.parent
    git_root = repository_root(directory)
    directories: list[Path] = []
    for candidate in (directory, *directory.parents):
        directories.append(candidate)
        if git_root is not None and candidate == git_root:
            break
    return directories


def _file_stamp(file: Path) -> _FileStamp | None:
    try:
        info = os.stat(file)
    except OSError:
        return None
    if not stat.S_ISREG(info.st_mode):
        return None
    return info.st_dev, info.st_ino, info.st_size, info.st_mtime_ns, info.st_ctime_ns


def _read_toml(file: Path, shown: str) -> dict[str, object]:
    try:
        text = file.read_text(encoding="utf-8")
    except OSError as error:
        raise ContractError(shown, f"could not read {shown}: {error.strerror}") from error
    except UnicodeDecodeError as error:
        raise ContractError(shown, f"invalid UTF-8 in {shown}: {error}") from error
    try:
        document = tomllib.loads(text)
    except tomllib.TOMLDecodeError as error:
        raise ContractError(shown, f"invalid TOML in {shown}: {error}") from error
    return dict[str, object](document)


@lru_cache(maxsize=256)
def _cached_contract(
    file_path: str, current: str, root_dir: str, *, is_pyproject: bool, stamp: _FileStamp
) -> RepoContract | None:
    del stamp
    shown = relative_to(os.path.realpath(file_path), current)
    document = _read_toml(Path(file_path), shown)
    if not is_pyproject:
        return parse_contract(document, shown, root_dir)
    tool = document.get("tool")
    if not isinstance(tool, dict) or "pristine" not in tool:
        return None
    section = tool["pristine"]
    if not isinstance(section, dict):
        raise ContractError(shown, "[tool.pristine] must be a TOML table")
    return parse_contract(dict[str, object](section), shown, root_dir)


def _contract_in_directory(directory: Path, current: str) -> RepoContract | None:
    root_dir = directory.as_posix()
    dedicated = directory / CONTRACT_FILE
    if (stamp := _file_stamp(dedicated)) is not None:
        return _cached_contract(str(dedicated), current, root_dir, is_pyproject=False, stamp=stamp)
    pyproject = directory / PYPROJECT_FILE
    if (stamp := _file_stamp(pyproject)) is None:
        return None
    return _cached_contract(str(pyproject), current, root_dir, is_pyproject=True, stamp=stamp)


def load_contract(start: Path | None = None) -> RepoContract:
    current = os.getcwd()
    for directory in _search_directories(Path(".") if start is None else start):
        found = _contract_in_directory(directory, current)
        if found is not None:
            return found
    return _EMPTY_CONTRACT


def contract_relative(path: str, root_dir: str | None) -> str:
    if root_dir is None:
        return path
    return relative_to(os.path.realpath(path), root_dir)


@lru_cache(maxsize=4096)
def matches_glob(path: str, pattern: str) -> bool:
    candidate = PurePosixPath(path)
    cleaned = pattern.rstrip("/")
    return bool(cleaned) and (candidate.full_match(cleaned) or candidate.full_match(f"{cleaned}/**"))


def cwd_exclude_patterns(patterns: tuple[str, ...], root_dir: str | None) -> list[str]:
    if root_dir is None or not patterns:
        return list(patterns)
    cwd = Path.cwd().resolve().as_posix()
    normalized_root = root_dir.rstrip("/")
    if cwd == root_dir:
        return list(patterns)
    if cwd.startswith(f"{normalized_root}/"):
        prefix = cwd.removeprefix(f"{normalized_root}/") + "/"
        adjusted = [pattern.removeprefix(prefix) for pattern in patterns if pattern.startswith(prefix)]
        return [*patterns, *adjusted]
    rel_root = relative_to(root_dir, cwd).rstrip("/")
    return [f"{rel_root}/{cleaned}" for pattern in patterns if (cleaned := pattern.lstrip("/"))]
