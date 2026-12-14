import os
import re
from collections import defaultdict
from contextlib import suppress

from pristine.files import path_roles
from pristine.reports.findings import Finding, Severity

CHECK_ID = "STR-9"
SCRIPT_SUFFIXES = frozenset({".ts", ".tsx", ".mts", ".cts", ".js", ".jsx", ".mjs", ".cjs"})
CODE_SUFFIXES = SCRIPT_SUFFIXES | {".py", ".pyi"}
ROUTING_FOLDERS = frozenset({"app", "pages", "routes", "functions", "api"})
PRESCRIBED_FOLDERS = frozenset({"services", "scripts", "bin", "cmd", "static", "public"})
VAGUE_NAMES = frozenset({"common", "misc", "helpers", "utils", "util"})
VAGUE_SPLIT_FILE = re.compile(r"(?:_part\d+|_helpers?\d+|_extra|_misc|_utils?\d*)(?:\.[^.]+)$", re.IGNORECASE)
IGNORED_ENTRIES = frozenset({"__pycache__", path_roles.RESULT_CACHE_DIRECTORY})
WORD_BOUNDARY = re.compile(r"[_.\-\s()\[\]]+|(?<=[a-z0-9])(?=[A-Z])")
LONE_MSG = "folder '{}/' holds only this file; move the file into the parent directory, or into the folder of the files it belongs with"
VAGUE_MSG = "vague bucket directory '{}/'; name the directory after the responsibility its files share, or move each file beside the code that uses it"
VAGUE_SPLIT_MSG = (
    "vague split filename '{}'; name modules after a real domain responsibility instead of slicing mechanically "
    "into '_part2'/'_helpers'/'_extra' files"
)

type Directories = dict[str, list[str]]


def _dir_of(p: str) -> str:
    return "" if (s := p.rfind("/")) < 0 else ("/" if s == 0 else p[:s])


def is_code_name(name: str) -> bool:
    if (dot := name.rfind(".")) <= 0 or name.endswith(".d.ts") or ".stories." in name:
        return False
    sfx = os.path.splitext(name)[1] if name[0] == "." else name[dot:]
    return sfx in CODE_SUFFIXES or sfx.lower() in CODE_SUFFIXES


def _can_merge(parent: str, mcache: dict[str, bool]) -> bool:
    if (cached := mcache.get(parent)) is not None:
        return cached
    with suppress(OSError):
        sibs = [f"{parent}/{n}" for n in os.listdir(parent) if n not in IGNORED_ENTRIES]
        dirs = sum(map(os.path.isdir, sibs))
        code = sum(is_code_name(p[p.rfind("/") + 1 :]) and os.path.isfile(p) for p in sibs)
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


def single_file_folders(directories: Directories, checked_by_dir: Directories) -> list[Finding]:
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


def vague_split_files(checked_paths: list[str]) -> list[Finding]:
    findings: list[Finding] = []
    for path in sorted(set(checked_paths)):
        name = path[path.rfind("/") + 1 :]
        if is_code_name(name) and VAGUE_SPLIT_FILE.search(name) is not None:
            findings.append(Finding(path, 1, CHECK_ID, Severity.WARNING, VAGUE_SPLIT_MSG.format(name)))
    return findings


def vague_buckets(directories: Directories) -> list[Finding]:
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
