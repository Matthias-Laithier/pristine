import os
import re
from collections import Counter, defaultdict
from dataclasses import replace
from pathlib import Path, PurePosixPath

from pristine.checks.definitions import PathCheck
from pristine.files.classification import is_generated
from pristine.files.path_roles import RESULT_CACHE_DIRECTORY, is_test_path, is_vendored
from pristine.imports.repository import with_repository_files
from pristine.reports.findings import Finding, Severity

CHECK_ID, HEADER_BYTES, TARGET_FILES, HARD_LIMIT_FILES = "STR-9", 8192, 8, 15
SCRIPT_SUFFIXES = frozenset({".ts", ".tsx", ".mts", ".cts", ".js", ".jsx", ".mjs", ".cjs"})
CODE_SUFFIXES = SCRIPT_SUFFIXES | {".py", ".pyi"}
GENERATED_FOLDER_MARKERS = ("generated", "__generated__")
PLACED_FOLDER_NAMES = frozenset({"gen", "codegen", "dist", "build", "out", "esm", "cjs", "alembic", "migrate"})
SAMPLE_FOLDER_NAMES = frozenset({"template", "templates", "example", "examples", "stories", "storybook", "docs", "doc"})
COUNT_ROUTING_FOLDERS = frozenset({"pages", "routes"})
SINGLE_ROUTING_FOLDERS = frozenset({"app", "pages", "routes", "functions", "api"})
PRESCRIBED_FOLDERS = frozenset({"services", "scripts", "bin", "cmd", "static", "public"})
VAGUE_BUCKET_NAMES = frozenset({"common", "misc", "helpers", "utils", "util"})
PACKAGE_MARKERS = frozenset({"__init__.py", "__main__.py"})
IGNORED_ENTRIES = frozenset({"__pycache__", RESULT_CACHE_DIRECTORY})
CURRENT_DIRECTORY = PurePosixPath(".")
WORD_BOUNDARY = re.compile(r"[_.\-\s()\[\]]+|(?<=[a-z0-9])(?=[A-Z])")

type Directories = dict[PurePosixPath, list[PurePosixPath]]


def is_code(path: PurePosixPath) -> bool:
    return path.suffix.lower() in CODE_SUFFIXES and not (path.name.endswith(".d.ts") or ".stories." in path.name)


def is_placed_folder(name: str) -> bool:
    low = name.lower()
    return (
        low in PLACED_FOLDER_NAMES
        or low.startswith(".")
        or low.endswith(GENERATED_FOLDER_MARKERS)
        or "migration" in low
    )


def is_counted_code(path: PurePosixPath) -> bool:
    return is_code(path) and not (
        is_test_path(path) or is_vendored(path) or any(is_placed_folder(n) for n in path.parts[:-1])
    )


def _is_non_sample(path: PurePosixPath) -> bool:
    return SAMPLE_FOLDER_NAMES.isdisjoint(name.lower() for name in path.parts[:-1])


def is_grouped_code(path: PurePosixPath) -> bool:
    return is_counted_code(path) and _is_non_sample(path)


def directory_finding(files: list[PurePosixPath], message: str, severity: Severity = Severity.WARNING) -> Finding:
    return Finding(str(min(files)), 1, CHECK_ID, severity, message)


def _read_header(path: PurePosixPath) -> str:
    try:
        with open(path, "rb") as source:
            return source.read(HEADER_BYTES).decode(errors="replace")
    except OSError:
        return ""


def holds_generated_code(files: list[PurePosixPath]) -> bool:
    return any(is_generated(_read_header(path)) for path in files)


def _is_empty_init(path: PurePosixPath) -> bool:
    try:
        return path.name == "__init__.py" and not Path(path).read_text(errors="replace").strip()
    except OSError:
        return False


def _count_finding(files: list[PurePosixPath]) -> Finding | None:
    if len(files) <= TARGET_FILES:
        return None
    counted = [
        p
        for p in files
        if not (p.suffix.lower() in SCRIPT_SUFFIXES and p.parent.name.lower() in COUNT_ROUTING_FOLDERS)
        and not _is_empty_init(p)
    ]
    if len(counted) <= TARGET_FILES:
        return None
    msg = (
        f"directory holds {len(counted)} code files, over the target of {TARGET_FILES} "
        f"(hard limit {HARD_LIMIT_FILES}); move each set of files that share a responsibility into a "
        "subdirectory named after it"
    )
    return Finding(
        str(min(counted)), 1, CHECK_ID, Severity.ERROR if len(counted) > HARD_LIMIT_FILES else Severity.WARNING, msg
    )


def _entries_of(directory: PurePosixPath) -> list[PurePosixPath]:
    try:
        return [directory / name for name in os.listdir(directory) if name not in IGNORED_ENTRIES]
    except OSError:
        return []


def _is_lone_file(files: list[PurePosixPath], layouts: set[str]) -> bool:
    path = files[0]
    if (
        len(files) > 1
        or path.parent == CURRENT_DIRECTORY
        or path.parent.name.lower() in layouts
        or f"{path.parent.parent}/{path.name}" in layouts
    ):
        return False
    folder_words = [w.lower() for w in WORD_BOUNDARY.split(path.parent.name) if w]
    file_words = [w.lower() for w in WORD_BOUNDARY.split(path.name) if w]
    folders = {name.lower() for name in path.parts[:-1]}
    conventional = (
        path.name in PACKAGE_MARKERS
        or path.stem == "index"
        or file_words[: len(folder_words)] == folder_words
        or "test" in folder_words
        or (path.suffix in SCRIPT_SUFFIXES and not SINGLE_ROUTING_FOLDERS.isdisjoint(folders))
        or not PRESCRIBED_FOLDERS.isdisjoint(folders)
    )
    if conventional or _entries_of(path.parent) != [path]:
        return False
    siblings = _entries_of(path.parent.parent)
    return sum(os.path.isdir(s) for s in siblings) <= sum(os.path.isfile(s) and is_code(s) for s in siblings)


def _single_file_folders(directories: Directories, checked_by_dir: dict[PurePosixPath, list[str]]) -> list[Finding]:
    slots = Counter((d.parent, p.name) for d, files in directories.items() for p in files)
    layouts = {d.name.lower() for d, files in directories.items() if len(files) > 1} | {
        f"{parent}/{name}" for (parent, name), count in slots.items() if count > 1
    }
    return [
        directory_finding(
            files,
            f"folder '{d.name}/' holds only this file; move the file into the parent directory, "
            "or into the folder of the files it belongs with",
        )
        for d, files in directories.items()
        if d in checked_by_dir and _is_lone_file(files, layouts)
    ]


def _vague_buckets(directories: Directories) -> list[Finding]:
    buckets: Directories = defaultdict(list)
    for path in (p for files in directories.values() for p in files):
        pos = next((i for i, n in enumerate(path.parts[:-1]) if n.lower() in VAGUE_BUCKET_NAMES), None)
        if pos is not None:
            buckets[PurePosixPath(*path.parts[: pos + 1])].append(path)
    return [
        directory_finding(
            files,
            f"vague bucket directory '{bucket.name}/'; name the directory after the responsibility its files share, "
            "or move each file beside the code that uses it",
        )
        for bucket, files in buckets.items()
    ]


def check_directory_grouping(paths: list[str]) -> list[Finding]:
    checked_by_dir: dict[PurePosixPath, list[str]] = defaultdict(list)
    for path in paths:
        checked_by_dir[PurePosixPath(path).parent].append(path)
    directories: Directories = defaultdict(list)
    for raw in with_repository_files(paths):
        if os.path.splitext(raw)[1].lower() in CODE_SUFFIXES and is_counted_code(path := PurePosixPath(raw)):
            directories[path.parent].append(path)
    grouped = {d: kept for d, files in directories.items() if (kept := [p for p in files if _is_non_sample(p)])}
    crowded = [f for d in checked_by_dir if d in directories and (f := _count_finding(directories[d])) is not None]
    generated, kept = dict[PurePosixPath, bool](), list[Finding]()
    for finding in [*crowded, *_single_file_folders(grouped, checked_by_dir), *_vague_buckets(grouped)]:
        if (parent := PurePosixPath(finding.path).parent) not in checked_by_dir:
            continue
        if (is_gen := generated.get(parent)) is None:
            is_gen = generated[parent] = holds_generated_code(directories[parent])
        if not is_gen:
            checked = checked_by_dir[parent]
            kept.append(finding if finding.path in checked else replace(finding, path=min(checked)))
    return kept


CHECK = PathCheck(
    check_id=CHECK_ID,
    title="Directory Layout",
    summary=(
        "Directories holding more than 8 code files directly (error above 15), folders holding a single code "
        "file, and vague bucket directories (common/, misc/, helpers/, utils/, util/). Empty __init__.py files, "
        "file-based routes, migrations, generated, vendored, and test paths are exempt."
    ),
    run=check_directory_grouping,
)
