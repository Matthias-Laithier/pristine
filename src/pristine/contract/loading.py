import os
import tomllib
from pathlib import Path, PurePosixPath

from pristine.contract.schema import ContractError, RepoContract, parse_contract
from pristine.files.discovery import relative_to
from pristine.services.git import repository_root

CONTRACT_FILE = "pristine.toml"
PYPROJECT_FILE = "pyproject.toml"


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


def _contract_in_directory(directory: Path, current: str) -> RepoContract | None:
    root_dir = directory.resolve().as_posix()
    dedicated = directory / CONTRACT_FILE
    if dedicated.is_file():
        shown = relative_to(dedicated.resolve().as_posix(), current)
        return parse_contract(_read_toml(dedicated, shown), shown, root_dir)
    pyproject = directory / PYPROJECT_FILE
    if not pyproject.is_file():
        return None
    shown = relative_to(pyproject.resolve().as_posix(), current)
    document = _read_toml(pyproject, shown)
    tool = document.get("tool")
    if not isinstance(tool, dict) or "pristine" not in tool:
        return None
    section = tool["pristine"]
    if not isinstance(section, dict):
        raise ContractError(shown, "[tool.pristine] must be a TOML table")
    return parse_contract(dict[str, object](section), shown, root_dir)


def load_contract(start: Path | None = None) -> RepoContract:
    current = os.getcwd()
    for directory in _search_directories(Path(".") if start is None else start):
        found = _contract_in_directory(directory, current)
        if found is not None:
            return found
    return RepoContract()


def contract_relative(path: str, root_dir: str | None) -> str:
    if root_dir is None:
        return path
    resolved = os.path.realpath(path)
    return relative_to(resolved, root_dir)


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
