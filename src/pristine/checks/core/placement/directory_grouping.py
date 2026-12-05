import os
import re
from collections import Counter, defaultdict
from contextlib import suppress
from dataclasses import replace
from functools import lru_cache
from itertools import chain
from pathlib import PurePosixPath

from pristine.checks.core.readability.function_clones import (
    ExtractionCache,
    is_test_directory,
    is_test_name,
    source_path,
)
from pristine.checks.definitions import PathCheck
from pristine.files.classification import is_generated
from pristine.files.path_roles import RESULT_CACHE_DIRECTORY, VENDORED_DIRECTORIES
from pristine.imports.repository import with_repository_files
from pristine.reports.findings import Finding, Severity

CHECK_ID, HEADER_BYTES, TARGET_FILES, HARD_LIMIT_FILES = "STR-9", 8192, 8, 15
SCRIPT_SUFFIXES = frozenset({".ts", ".tsx", ".mts", ".cts", ".js", ".jsx", ".mjs", ".cjs"})
CODE_SUFFIXES = SCRIPT_SUFFIXES | {".py", ".pyi"}
PLACED_FOLDER_NAMES = frozenset({"gen", "codegen", "dist", "build", "out", "esm", "cjs", "alembic", "migrate"})
SAMPLE_FOLDER_NAMES = frozenset({"template", "templates", "example", "examples", "stories", "storybook", "docs", "doc"})
SINGLE_ROUTING_FOLDERS = frozenset({"app", "pages", "routes", "functions", "api"})
PRESCRIBED_FOLDERS = frozenset({"services", "scripts", "bin", "cmd", "static", "public"})
VAGUE_BUCKET_NAMES = frozenset({"common", "misc", "helpers", "utils", "util"})
IGNORED_ENTRIES = frozenset({"__pycache__", RESULT_CACHE_DIRECTORY})
WORD_BOUNDARY = re.compile(r"[_.\-\s()\[\]]+|(?<=[a-z0-9])(?=[A-Z])")

type Directories = dict[str, list[str]]


def _is_code_name(name: str) -> bool:
    return os.path.splitext(name)[1].lower() in CODE_SUFFIXES and not (name.endswith(".d.ts") or ".stories." in name)


@lru_cache(maxsize=8192)
def _directory_status(directory: str) -> tuple[bool, bool]:
    parts = PurePosixPath(directory).parts
    lowered = [part.lower() for part in parts]
    if is_test_directory(directory) or not VENDORED_DIRECTORIES.isdisjoint(parts):
        return False, False
    placed = any(n.startswith(".") or n.endswith("generated") or "migration" in n for n in lowered)
    counted = not placed and PLACED_FOLDER_NAMES.isdisjoint(lowered)
    return counted, counted and SAMPLE_FOLDER_NAMES.isdisjoint(lowered)


def is_grouped_code(path: str) -> bool:
    directory, name = os.path.split(source_path(path))
    return _directory_status(directory)[1] and _is_code_name(name) and not is_test_name(name)


def _is_generated_file(path: str) -> bool:
    try:
        with open(path, "rb") as source:
            return is_generated(source.read(HEADER_BYTES).decode(errors="replace"))
    except OSError:
        return False


def holds_generated_code(files: list[str], cache: ExtractionCache | None) -> bool:
    return any(
        _is_generated_file(path)
        if cache is None
        else cache.header_flag(path, HEADER_BYTES, is_generated, _is_generated_file)
        for path in files
    )


def _is_empty_init(path: str) -> bool:
    if not path.endswith("/__init__.py") and path != "__init__.py":
        return False
    try:
        with open(path, errors="replace") as source:
            return not source.read().strip()
    except OSError:
        return False


def _count_finding(directory: str, files: list[str]) -> Finding | None:
    is_routing = os.path.basename(directory).lower() in {"pages", "routes"}
    counted = [
        p
        for p in files
        if not (is_routing and os.path.splitext(p)[1].lower() in SCRIPT_SUFFIXES) and not _is_empty_init(p)
    ]
    if len(counted) <= TARGET_FILES:
        return None
    msg = (
        f"directory holds {len(counted)} code files, over the target of {TARGET_FILES} (hard limit {HARD_LIMIT_FILES}); "
        "move each set of files that share a responsibility into a subdirectory named after it"
    )
    severity = Severity.ERROR if len(counted) > HARD_LIMIT_FILES else Severity.WARNING
    return Finding(min(counted), 1, CHECK_ID, severity, msg)


def _is_lone_file(directory: str, name: str) -> bool:
    parent, folder = os.path.split(directory)
    folder_words = [w.lower() for w in WORD_BOUNDARY.split(folder) if w]
    file_words = [w.lower() for w in WORD_BOUNDARY.split(name) if w]
    folders = set(directory.lower().split("/"))
    conventional = (
        name in {"__init__.py", "__main__.py"}
        or os.path.splitext(name)[0] == "index"
        or file_words[: len(folder_words)] == folder_words
        or "test" in folder_words
        or (os.path.splitext(name)[1] in SCRIPT_SUFFIXES and not SINGLE_ROUTING_FOLDERS.isdisjoint(folders))
        or not PRESCRIBED_FOLDERS.isdisjoint(folders)
    )
    if conventional:
        return False
    with suppress(OSError):
        entries = [n for n in os.listdir(directory) if n not in IGNORED_ENTRIES]
        return entries == [name] and _can_merge_into(parent or ".")
    return False


def _can_merge_into(parent: str) -> bool:
    try:
        names = os.listdir(parent)
    except OSError:
        return True
    siblings = [os.path.join(parent, name) for name in names if name not in IGNORED_ENTRIES]
    directories = sum(map(os.path.isdir, siblings))
    return directories <= sum(_is_code_name(os.path.basename(p)) and os.path.isfile(p) for p in siblings)


def _single_file_folders(directories: Directories, checked_by_dir: Directories) -> list[Finding]:
    slots = Counter((os.path.dirname(d), os.path.basename(p)) for d, files in directories.items() for p in files)
    layouts = {os.path.basename(d).lower() for d, files in directories.items() if len(files) > 1}
    findings = []
    for directory, files in directories.items():
        if not os.path.basename(directory) or len(files) != 1 or directory not in checked_by_dir:
            continue
        parent, folder = os.path.split(directory)
        name = os.path.basename(files[0])
        if folder.lower() not in layouts and slots[parent, name] <= 1 and _is_lone_file(directory, name):
            msg = (
                f"folder '{folder}/' holds only this file; move the file into the parent directory, "
                "or into the folder of the files it belongs with"
            )
            findings.append(Finding(files[0], 1, CHECK_ID, Severity.WARNING, msg))
    return findings


def _vague_buckets(directories: Directories) -> list[Finding]:
    buckets: Directories = defaultdict(list)
    for directory, files in directories.items():
        parts = directory.split("/")
        pos = next((i for i, n in enumerate(parts) if n.lower() in VAGUE_BUCKET_NAMES), None)
        if pos is not None:
            buckets["/".join(parts[: pos + 1])].extend(files)
    findings = []
    for bucket, files in buckets.items():
        msg = (
            f"vague bucket directory '{os.path.basename(bucket)}/'; name the directory after the responsibility "
            "its files share, or move each file beside the code that uses it"
        )
        findings.append(Finding(min(files, key=lambda path: path.split("/")), 1, CHECK_ID, Severity.WARNING, msg))
    return findings


def check_directory_grouping(paths: list[str]) -> list[Finding]:
    checked_by_dir: Directories = defaultdict(list)
    for path in paths:
        checked_by_dir[os.path.dirname(source_path(path))].append(path)
    directories: Directories = defaultdict(list)
    for raw in with_repository_files(paths):
        if not _is_code_name(os.path.basename(raw)):
            continue
        directory, name = os.path.split(path := source_path(raw))
        if _directory_status(directory)[0] and not is_test_name(name):
            directories[directory].append(path)
    grouped = {d: files for d, files in directories.items() if _directory_status(d)[1]}
    counts = (_count_finding(d, directories[d]) for d in checked_by_dir if len(directories.get(d, ())) > TARGET_FILES)
    cache = ExtractionCache.open("layout-generated-headers-v1")
    generated, kept = dict[str, bool](), list[Finding]()
    for finding in chain(counts, _single_file_folders(grouped, checked_by_dir), _vague_buckets(grouped)):
        if finding is None or (parent := os.path.dirname(finding.path)) not in checked_by_dir:
            continue
        if (is_gen := generated.get(parent)) is None:
            is_gen = generated[parent] = holds_generated_code(directories[parent], cache)
        if not is_gen and (checked := checked_by_dir[parent]):
            kept.append(finding if finding.path in checked else replace(finding, path=min(checked)))
    if cache is not None:
        cache.save()
    return kept


CHECK = PathCheck(
    CHECK_ID,
    "Directory Layout",
    "Directories holding more than 8 code files directly (error above 15), "
    "folders holding a single code file, and vague bucket directories (common/, misc/, helpers/, utils/, util/). "
    "Empty __init__.py files, file-based routes, migrations, generated, vendored, and test paths are exempt.",
    check_directory_grouping,
)
