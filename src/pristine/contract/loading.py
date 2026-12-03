import os
import tomllib
from pathlib import Path

from pristine.contract.schema import ContractError, RepoContract, parse_contract
from pristine.files.discovery import relative_to
from pristine.services.git import repository_root

CONTRACT_FILE = "pristine.toml"
PYPROJECT_FILE = "pyproject.toml"


def _anchor_root(start: Path) -> Path:
    resolved = start.resolve()
    directory = resolved if resolved.is_dir() else resolved.parent
    git_root = repository_root(directory)
    if git_root is not None:
        return git_root
    for candidate in (directory, *directory.parents):
        if (candidate / CONTRACT_FILE).is_file() or (candidate / PYPROJECT_FILE).is_file():
            return candidate
    return directory


def _read_toml(file: Path, shown: str) -> dict[str, object]:
    try:
        text = file.read_text(encoding="utf-8")
    except OSError as error:
        raise ContractError(shown, f"could not read {shown}: {error.strerror}") from error
    try:
        document = tomllib.loads(text)
    except tomllib.TOMLDecodeError as error:
        raise ContractError(shown, f"invalid TOML in {shown}: {error}") from error
    return dict[str, object](document)


def load_contract(start: Path | None = None) -> RepoContract:
    root = _anchor_root(Path(".") if start is None else start)
    current = os.getcwd()
    dedicated = root / CONTRACT_FILE
    if dedicated.is_file():
        shown = relative_to(dedicated.resolve().as_posix(), current)
        return parse_contract(_read_toml(dedicated, shown), shown)
    pyproject = root / PYPROJECT_FILE
    if not pyproject.is_file():
        return RepoContract()
    shown = relative_to(pyproject.resolve().as_posix(), current)
    document = _read_toml(pyproject, shown)
    tool = document.get("tool")
    if not isinstance(tool, dict) or "pristine" not in tool:
        return RepoContract()
    section = tool["pristine"]
    if not isinstance(section, dict):
        raise ContractError(shown, "[tool.pristine] must be a TOML table")
    return parse_contract(dict[str, object](section), shown)
