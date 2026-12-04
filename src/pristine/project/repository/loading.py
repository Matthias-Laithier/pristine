import os
import re
from dataclasses import dataclass, field
from functools import cached_property
from pathlib import Path

from pristine.files.discovery import relative_to
from pristine.files.path_roles import CACHE_DIRECTORIES, VENDORED_DIRECTORIES
from pristine.project.repository.makefile import Makefile, load_makefile
from pristine.project.repository.manifests import MANIFEST_READERS, Manifest
from pristine.project.repository.tools import Ecosystem
from pristine.services.git import UNIGNORED_FILES, ls_files

MAKEFILE_NAMES = ("GNUmakefile", "makefile", "Makefile")
TEMPLATE_DIRECTORIES = frozenset({"template", "templates"})
IGNORED_DIRECTORY_NAMES = VENDORED_DIRECTORIES | CACHE_DIRECTORIES
CONTAINER_BUILD_FILE = re.compile(r"^(?:(?:Dockerfile|Containerfile)(?:\..+)?|.+\.[Dd]ockerfile)$")


@dataclass
class SourceReader:
    root: Path
    checked: set[str] = field(default_factory=set)
    unchecked: dict[str, str] = field(default_factory=dict)
    _cache: dict[str, str | None] = field(default_factory=dict, repr=False)
    _resolved_root: Path = field(init=False, repr=False)

    def __post_init__(self) -> None:
        self._resolved_root = self.root.resolve()

    def text(self, relative: str) -> str | None:
        if relative in self._cache:
            return self._cache[relative]
        try:
            content = (self.root / relative).read_text(encoding="utf-8")
        except (OSError, UnicodeDecodeError) as error:
            self.unchecked[relative] = f"unreadable: {error}"
            self._cache[relative] = None
            return None
        self.checked.add(relative)
        self._cache[relative] = content
        return content

    def reject(self, relative: str, reason: str) -> None:
        self.checked.discard(relative)
        self.unchecked[relative] = reason

    def is_local_file(self, relative: str) -> bool:
        candidate = (self.root / relative).resolve()
        return candidate.is_relative_to(self._resolved_root) and candidate.is_file()


@dataclass(frozen=True)
class Project:
    root: Path
    entries: frozenset[str]
    files: tuple[str, ...]
    makefile_path: str | None
    makefile: Makefile | None
    manifests: dict[Ecosystem, list[Manifest]]
    reader: SourceReader
    cache: dict[str, object] = field(default_factory=dict, repr=False, compare=False)

    @cached_property
    def file_names(self) -> frozenset[str]:
        return self.entries | {path.rsplit("/", 1)[-1] for path in self.files}

    def shown(self, relative: str) -> str:
        base = self.root.as_posix()
        full = base if relative == "." else f"{base}/{relative.removeprefix('./')}"
        return relative_to(full, os.getcwd())

    def files_named(self, names: tuple[str, ...]) -> list[str]:
        return [path for path in self.files if path.rsplit("/", 1)[-1] in names]

    def container_build_files(self) -> list[str]:
        return [path for path in self.files if CONTAINER_BUILD_FILE.match(path.rsplit("/", 1)[-1])]

    def root_manifest(self, ecosystem: Ecosystem) -> Manifest | None:
        filename, _ = MANIFEST_READERS[ecosystem]
        return next((manifest for manifest in self.manifests[ecosystem] if manifest.path == filename), None)


def _kept_project_file(root_text: str, name: str) -> bool:
    parts = name.split("/")
    return (
        TEMPLATE_DIRECTORIES.isdisjoint(parts)
        and (len(parts) == 1 or IGNORED_DIRECTORY_NAMES.isdisjoint(parts[:-1]))
        and os.path.isfile(f"{root_text}/{name}")
    )


def _scan_relative(directory: str, prefix: str, files: list[str], pending: list[tuple[str, str]]) -> None:
    try:
        with os.scandir(directory) as scanned:
            entries = list(scanned)
    except OSError:
        return
    for entry in entries:
        name = entry.name
        if name.startswith(".") or name in TEMPLATE_DIRECTORIES:
            continue
        is_dir = entry.is_dir(follow_symlinks=False)
        if is_dir and name not in IGNORED_DIRECTORY_NAMES:
            pending.append((entry.path, f"{prefix}{name}/"))
        elif not is_dir and entry.is_file():
            files.append(f"{prefix}{name}")


def project_files(root: Path) -> tuple[str, ...]:
    root_text = os.fspath(root)
    names = ls_files(root, *UNIGNORED_FILES)
    if names is not None:
        return tuple(sorted(name for name in names if _kept_project_file(root_text, name)))
    files: list[str] = []
    pending = [(root_text, "")]
    while pending:
        directory, prefix = pending.pop()
        _scan_relative(directory, prefix, files, pending)
    return tuple(sorted(files))


def read_manifest(reader: SourceReader, ecosystem: Ecosystem, path: str) -> Manifest | None:
    _, parse = MANIFEST_READERS[ecosystem]
    text = reader.text(path)
    if text is None:
        return None
    try:
        return parse(path, text)
    except (ValueError, TypeError) as error:
        reader.reject(path, f"invalid {path}: {error}")
        return None


def manifest_paths(ecosystem: Ecosystem, entries: frozenset[str], files: tuple[str, ...]) -> list[str]:
    filename, _ = MANIFEST_READERS[ecosystem]
    return sorted({path for path in files if path.rsplit("/", 1)[-1] == filename} | ({filename} & entries))


def load_project(directory: Path) -> Project:
    root = directory.resolve()
    reader = SourceReader(root)
    with os.scandir(root) as scanned:
        entries = frozenset(entry.name for entry in scanned)
    files = project_files(root)
    makefile_path = next((name for name in MAKEFILE_NAMES if name in entries), None)
    makefile = load_makefile(reader, makefile_path) if makefile_path else None
    manifests = {
        ecosystem: [
            manifest
            for path in manifest_paths(ecosystem, entries, files)
            if (manifest := read_manifest(reader, ecosystem, path))
        ]
        for ecosystem in MANIFEST_READERS
    }
    return Project(root, entries, files, makefile_path, makefile, manifests, reader)
