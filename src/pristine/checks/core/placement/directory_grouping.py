import os
import re
from collections import defaultdict
from contextlib import suppress
from dataclasses import replace
from functools import lru_cache
from itertools import chain
from pathlib import PurePosixPath

from pristine.checks.core.readability.function_clones import ExtractionCache, source_path
from pristine.checks.definitions import PathCheck
from pristine.files import path_roles
from pristine.files.classification import is_generated
from pristine.imports import repository
from pristine.reports.findings import Finding, Severity

CHECK_ID, HEADER_BYTES, TARGET_FILES, HARD_LIMIT_FILES = "STR-9", 8192, 8, 15
SCRIPT_SUFFIXES = frozenset({".ts", ".tsx", ".mts", ".cts", ".js", ".jsx", ".mjs", ".cjs"})
CODE_SUFFIXES, GRAPH_SUFFIXES = SCRIPT_SUFFIXES | {".py", ".pyi"}, frozenset(repository.FULL_GRAPH_READERS)
EXTRA_SUFFIXES = frozenset({".pyi", *(s.upper() for s in CODE_SUFFIXES)})
PLACED_FOLDERS = frozenset({"gen", "codegen", "dist", "build", "out", "esm", "cjs", "alembic", "migrate"})
SAMPLE_FOLDERS = frozenset({"template", "templates", "example", "examples", "stories", "storybook", "docs", "doc"})
ROUTING_FOLDERS = frozenset({"app", "pages", "routes", "functions", "api"})
PRESCRIBED_FOLDERS = frozenset({"services", "scripts", "bin", "cmd", "static", "public"})
VAGUE_NAMES = frozenset({"common", "misc", "helpers", "utils", "util"})
IGNORED_ENTRIES = frozenset({"__pycache__", path_roles.RESULT_CACHE_DIRECTORY})
WORD_BOUNDARY = re.compile(r"[_.\-\s()\[\]]+|(?<=[a-z0-9])(?=[A-Z])")
LONE_MSG = "folder '{}/' holds only this file; move the file into the parent directory, or into the folder of the files it belongs with"
VAGUE_MSG = "vague bucket directory '{}/'; name the directory after the responsibility its files share, or move each file beside the code that uses it"
COUNT_MSG = "directory holds {} code files, over the target of 8 (hard limit 15); move each set of files that share a responsibility into a subdirectory named after it"
SUMMARY = "Directories holding more than 8 code files directly (error above 15), folders holding a single code file, and vague bucket directories (common/, misc/, helpers/, utils/, util/). Empty __init__.py files, file-based routes, migrations, generated, vendored, and test paths are exempt."
type Directories = dict[str, list[str]]


def _norm(p: str) -> str:
    return source_path(p) if not p or "//" in p or "/./" in p or p.startswith("./") or p.endswith(("/", "/.")) else p


def _dir_of(p: str) -> str:
    return "" if (s := p.rfind("/")) < 0 else ("/" if s == 0 else p[:s])


def _is_code_name(name: str) -> bool:
    if (dot := name.rfind(".")) <= 0 or name.endswith(".d.ts") or ".stories." in name:
        return False
    sfx = os.path.splitext(name)[1] if name[0] == "." else name[dot:]
    return sfx in CODE_SUFFIXES or sfx.lower() in CODE_SUFFIXES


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


def _can_merge(parent: str, mcache: dict[str, bool]) -> bool:
    if (cached := mcache.get(parent)) is not None:
        return cached
    with suppress(OSError):
        sibs = [f"{parent}/{n}" for n in os.listdir(parent) if n not in IGNORED_ENTRIES]
        dirs = sum(map(os.path.isdir, sibs))
        code = sum(_is_code_name(p[p.rfind("/") + 1 :]) and os.path.isfile(p) for p in sibs)
        return mcache.setdefault(parent, dirs <= code)
    return mcache.setdefault(parent, True)


def _is_lone(directory: str, parent: str, folder: str, name: str, mcache: dict[str, bool]) -> bool:
    fw, nw = [w.lower() for w in WORD_BOUNDARY.split(folder) if w], [w.lower() for w in WORD_BOUNDARY.split(name) if w]
    folders, dot = set(directory.lower().split("/")), name.rfind(".")
    stem, ext = (name[:dot], name[dot:]) if dot > 0 and name[0] != "." else os.path.splitext(name)
    if name in {"__init__.py", "__main__.py"} or stem == "index" or nw[: len(fw)] == fw or "test" in fw:
        return False
    if not PRESCRIBED_FOLDERS.isdisjoint(folders) or (
        ext in SCRIPT_SUFFIXES and not ROUTING_FOLDERS.isdisjoint(folders)
    ):
        return False
    with suppress(OSError):
        entries = [n for n in os.listdir(directory) if n not in IGNORED_ENTRIES]
        return entries == [name] and _can_merge(parent or ".", mcache)
    return False


def _single_file_folders(directories: Directories, checked_by_dir: Directories) -> list[Finding]:
    layouts, singles = set[str](), list[tuple[str, str, str, str, str]]()
    for d, files in directories.items():
        folder = d[d.rfind("/") + 1 :]
        if len(files) > 1:
            layouts.add(folder.lower())
        elif folder and d in checked_by_dir:
            singles.append((d, _dir_of(d), folder, files[0][files[0].rfind("/") + 1 :], files[0]))
    if not (singles := [i for i in singles if i[2].lower() not in layouts]):
        return []
    needed, slots, mcache = {i[1] for i in singles}, {(i[1], i[3]): 0 for i in singles}, dict[str, bool]()
    for key in ((p, f[f.rfind("/") + 1 :]) for d, fs in directories.items() if (p := _dir_of(d)) in needed for f in fs):
        if key in slots:
            slots[key] += 1
    return [
        Finding(fp, 1, CHECK_ID, Severity.WARNING, LONE_MSG.format(fld))
        for d, par, fld, nm, fp in singles
        if slots[par, nm] <= 1 and _is_lone(d, par, fld, nm, mcache)
    ]


def _vague_buckets(directories: Directories) -> list[Finding]:
    buckets: Directories = defaultdict(list)
    for d, files in directories.items():
        parts = d.split("/")
        pos = next((i for i, n in enumerate(parts) if n.lower() in VAGUE_NAMES), None)
        if pos is not None:
            buckets["/".join(parts[: pos + 1])].extend(files)
    return [
        Finding(
            min(f, key=lambda p: p.split("/")), 1, CHECK_ID, Severity.WARNING, VAGUE_MSG.format(b[b.rfind("/") + 1 :])
        )
        for b, f in buckets.items()
    ]


def _has_generated(files: list[str], sources: set[str], cbox: list[ExtractionCache | None]) -> bool:
    if not (unchecked := [p for p in files if p not in sources]):
        return False
    if not cbox:
        cbox.append(ExtractionCache.open("layout-generated-headers-v1"))
    cache = cbox[0]
    return any(
        _is_gen(p) if cache is None else cache.header_flag(p, HEADER_BYTES, is_generated, _is_gen) for p in unchecked
    )


def check_directory_grouping(paths: list[str]) -> list[Finding]:
    checked_by_dir, directories = defaultdict[str, list[str]](list), defaultdict[str, list[str]](list)
    for path in paths:
        checked_by_dir[_dir_of(_norm(path))].append(path)
    graph_files, _ = repository.expand_repository_files(paths, capture_stats=False, suffixes=GRAPH_SUFFIXES)
    extras, _ = repository.expand_repository_files(paths, capture_stats=False, suffixes=EXTRA_SUFFIXES)
    all_files = sorted({*graph_files, *extras}) if extras else graph_files
    for raw in all_files:
        name = (p := _norm(raw))[p.rfind("/") + 1 :]
        if _is_code_name(name) and not is_fast_test_name(name) and directory_status(d := _dir_of(p))[0]:
            directories[d].append(p)
    grouped = {d: files for d, files in directories.items() if directory_status(d)[1]}
    counts = (_count_finding(d, directories[d]) for d in checked_by_dir if len(directories.get(d, ())) > TARGET_FILES)
    sources, cbox = set(repository.repository_import_graph(paths)[0]), list[ExtractionCache | None]()
    generated, kept = dict[str, bool](), list[Finding]()
    for finding in chain(counts, _single_file_folders(grouped, checked_by_dir), _vague_buckets(grouped)):
        if finding is None or (parent := _dir_of(_norm(finding.path))) not in checked_by_dir:
            continue
        if (is_gen := generated.get(parent)) is None:
            is_gen = generated[parent] = _has_generated(directories[parent], sources, cbox)
        if not is_gen and (checked := checked_by_dir[parent]):
            kept.append(finding if finding.path in checked else replace(finding, path=min(checked)))
    if cbox and cbox[0] is not None:
        cbox[0].save()
    return kept


CHECK = PathCheck(CHECK_ID, "Directory Layout", SUMMARY, check_directory_grouping)
