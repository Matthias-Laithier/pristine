import os
from collections import defaultdict
from contextlib import suppress
from functools import lru_cache
from itertools import chain
from pathlib import PurePosixPath

from pristine.checks.core.placement.layout.layout_findings import (
    CHECK_ID,
    CODE_SUFFIXES,
    SCRIPT_SUFFIXES,
    is_code_name,
    single_file_folders,
    vague_buckets,
    vague_split_files,
)
from pristine.checks.core.readability.function_clones import check as clones_check
from pristine.checks.core.readability.function_clones import extraction_cache as clones_cache
from pristine.checks.definitions import PathCheck
from pristine.files import path_roles
from pristine.files.classification import is_generated
from pristine.imports.repository import files as repository_files
from pristine.imports.repository import graph as repository_graph
from pristine.reports.findings import Finding, Severity

HEADER_BYTES, TARGET_FILES, HARD_LIMIT_FILES = 8192, 8, 15
EXTRA_SUFFIXES = frozenset({".pyi", *(s.upper() for s in CODE_SUFFIXES)})
GRAPH_SUFFIXES = frozenset(repository_graph.FULL_GRAPH_READERS)
PLACED_FOLDERS = frozenset({"gen", "codegen", "dist", "build", "out", "esm", "cjs", "alembic", "migrate"})
SAMPLE_FOLDERS = frozenset({"template", "templates", "example", "examples", "stories", "storybook", "docs", "doc"})
COUNT_MSG = "directory holds {} code files, over the target of 8 (hard limit 15); move each set of files that share a responsibility into a subdirectory named after it"
SUMMARY = "Directories holding more than 8 code files directly (error above 15), folders holding a single code file, and vague bucket directories (common/, misc/, helpers/, utils/, util/). Empty __init__.py files, file-based routes, migrations, generated, vendored, and test paths are exempt."


def _norm(p: str) -> str:
    return (
        clones_check.source_path(p)
        if not p or "//" in p or "/./" in p or p.startswith("./") or p.endswith(("/", "/."))
        else p
    )


def _dir_of(p: str) -> str:
    return "" if (s := p.rfind("/")) < 0 else ("/" if s == 0 else p[:s])


def is_fast_test_name(name: str) -> bool:
    return name == path_roles.PYTEST_CONFTEST or (
        ("test" in name or ".spec." in name) and path_roles.TEST_FILE_NAME.fullmatch(name) is not None
    )


@lru_cache(maxsize=16384)
def directory_status(directory: str) -> tuple[bool, bool]:
    if not directory or directory == ".":
        return True, True
    parts = PurePosixPath(directory).parts if "//" in directory or "/./" in directory else directory.split("/")
    if not parts[0]:
        parts = ("/", *(p for p in parts if p))
    sample = True
    for part in parts:
        if part in path_roles.VENDORED_DIRECTORIES or path_roles.holds_test_material(part):
            return False, False
        low = part.lower()
        if low.startswith(".") or low.endswith("generated") or "migration" in low or low in PLACED_FOLDERS:
            return False, False
        sample = sample and low not in SAMPLE_FOLDERS
    return True, sample


def _is_gen(path: str) -> bool:
    with suppress(OSError), open(path, "rb") as src:
        return is_generated(src.read(HEADER_BYTES).decode(errors="replace"))
    return False


def _is_empty_init(path: str) -> bool:
    if not path.endswith("/__init__.py") and path != "__init__.py":
        return False
    with suppress(OSError), open(path, errors="replace") as src:
        return not src.read().strip()
    return False


def _count_finding(directory: str, files: list[str]) -> Finding | None:
    rt = directory[directory.rfind("/") + 1 :].lower() in {"pages", "routes"}
    counted = [
        p for p in files if not (rt and os.path.splitext(p)[1].lower() in SCRIPT_SUFFIXES) and not _is_empty_init(p)
    ]
    if len(counted) <= TARGET_FILES:
        return None
    sev = Severity.ERROR if len(counted) > HARD_LIMIT_FILES else Severity.WARNING
    return Finding(min(counted), 1, CHECK_ID, sev, COUNT_MSG.format(len(counted)))


def _has_generated(files: list[str], sources: set[str], cbox: list[clones_cache.ExtractionCache | None]) -> bool:
    if not (unchecked := [p for p in files if p not in sources]):
        return False
    if not cbox:
        cbox.append(clones_cache.ExtractionCache.open("layout-generated-headers-v1"))
    cache = cbox[0]
    return any(
        _is_gen(p) if cache is None else cache.header_flag(p, HEADER_BYTES, is_generated, _is_gen) for p in unchecked
    )


def check_directory_grouping(paths: list[str]) -> list[Finding]:
    checked_by_dir, directories = defaultdict[str, list[str]](list), defaultdict[str, list[str]](list)
    for path in paths:
        checked_by_dir[_dir_of(_norm(path))].append(path)
    graph_files, _ = repository_files.expand_repository_files(paths, capture_stats=False, suffixes=GRAPH_SUFFIXES)
    extras, _ = repository_files.expand_repository_files(paths, capture_stats=False, suffixes=EXTRA_SUFFIXES)
    all_files = sorted({*graph_files, *extras}) if extras else graph_files
    for raw in all_files:
        name = (p := _norm(raw))[p.rfind("/") + 1 :]
        if is_code_name(name) and not is_fast_test_name(name) and directory_status(d := _dir_of(p))[0]:
            directories[d].append(p)
    grouped = {d: files for d, files in directories.items() if directory_status(d)[1]}
    counts = (_count_finding(d, directories[d]) for d in checked_by_dir if len(directories.get(d, ())) > TARGET_FILES)
    sources, cbox = set(repository_graph.repository_import_graph(paths)[0]), list[clones_cache.ExtractionCache | None]()
    generated, kept = dict[str, bool](), list[Finding]()
    eligible_splits = [
        p for p in paths if not is_fast_test_name(p[p.rfind("/") + 1 :]) and directory_status(_dir_of(_norm(p)))[1]
    ]
    for finding in chain(
        counts, single_file_folders(grouped, checked_by_dir), vague_buckets(grouped), vague_split_files(eligible_splits)
    ):
        if finding is None or (parent := _dir_of(_norm(finding.path))) not in checked_by_dir:
            continue
        if (is_gen := generated.get(parent)) is None:
            is_gen = generated[parent] = _has_generated(directories[parent], sources, cbox)
        if not is_gen and (checked := checked_by_dir[parent]):
            kept.append(finding if finding.path in checked else finding._replace(path=min(checked)))
    if cbox and cbox[0] is not None:
        cbox[0].save()
    return kept


CHECK = PathCheck(CHECK_ID, "Directory Layout", SUMMARY, check_directory_grouping)
