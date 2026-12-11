import os
import re
import shutil
import subprocess
from collections.abc import Generator, Sequence
from contextlib import contextmanager, suppress
from contextvars import ContextVar
from pathlib import Path

GIT_TIMEOUT_SECONDS = 30
GIT_ENTRY = ".git"
UNIGNORED_FILES = ("--cached", "--others", "--exclude-standard")
DEFAULT_BRANCH_HEAD = "refs/remotes/origin/HEAD"
DEFAULT_BRANCH_FALLBACKS = ("refs/remotes/origin/main", "refs/remotes/origin/master")
UNCHANGED_LINE_COUNTS = ("0", "0")
_DIFF_COMMON = ("--numstat", "-z", "--no-renames", "--no-textconv")
EDITED_DIFF_OPTIONS = (*_DIFF_COMMON, "--ignore-all-space", "--ignore-blank-lines", "--diff-filter=M")
CHANGED_DIFF_OPTIONS = ("--name-only", "-z", "--diff-filter=ACMR")
_LINE_COMMON = ("-c", "core.quotePath=false", "diff", "-U0", "--no-color", "--no-ext-diff")
LINE_DIFF_OPTIONS = (*_LINE_COMMON, "--src-prefix=a/", "--dst-prefix=b/", "--diff-filter=ACMR")
HUNK_HEADER = re.compile(r"^@@ -\d+(?:,(?P<old>\d+))? \+(?P<start>\d+)(?:,(?P<new>\d+))? @@")
OCTAL_BASE = 8
_GIT_ESCAPES = {bytes([k]): bytes([v]) for k, v in zip(b'abfnrtv\\"', b'\a\b\f\n\r\t\v\\"', strict=True)}
_GIT_ESCAPE_RE = re.compile(rb'\\([0-7]{3}|[abfnrtv\\"])')

type _LsFilesCache = dict[tuple[Path, tuple[str, ...], tuple[str, ...]], list[str] | None]
_LS_FILES_CACHE: ContextVar[_LsFilesCache | None] = ContextVar("_LS_FILES_CACHE", default=None)


@contextmanager
def cache_ls_files() -> Generator[None]:
    token = _LS_FILES_CACHE.set({})
    try:
        yield
    finally:
        _LS_FILES_CACHE.reset(token)


def git_output(directory: Path, *arguments: str) -> str | None:
    if (git := shutil.which("git")) is None:
        return None
    try:
        args = [git, "-C", str(directory), *arguments]
        result = subprocess.run(args, capture_output=True, timeout=GIT_TIMEOUT_SECONDS, check=False)
    except OSError, subprocess.SubprocessError:
        return None
    return os.fsdecode(result.stdout) if result.returncode == 0 else None


def ls_files(directory: Path, *options: str, paths: Sequence[str] = ()) -> list[str] | None:
    cache = _LS_FILES_CACHE.get()
    key = (directory.resolve(), options, tuple(paths)) if cache is not None else None
    if cache is not None and key is not None and key in cache:
        return cache[key]
    extra = ("--", *paths) if paths else ()
    output = git_output(directory, "ls-files", *options, "-z", *extra)
    result = None if output is None else [name for name in output.split("\0") if name]
    if cache is not None and key is not None:
        cache[key] = result
    return result


def tracked_files(directory: Path) -> frozenset[str] | None:
    names = ls_files(directory, "--cached")
    return None if names is None else frozenset(names)


def repository_root(directory: Path) -> Path | None:
    resolved = directory.resolve()
    anchor = resolved if resolved.is_dir() else resolved.parent
    return next((folder for folder in (anchor, *anchor.parents) if (folder / GIT_ENTRY).exists()), None)


def ref_exists(root: Path, ref: str) -> bool:
    return git_output(root, "rev-parse", "--verify", "--quiet", ref) is not None


def default_branch(root: Path) -> str | None:
    content = ""
    if (root / GIT_ENTRY).is_dir():
        with suppress(OSError):
            content = (root / GIT_ENTRY / DEFAULT_BRANCH_HEAD).read_text(encoding="utf-8").strip()
    if content.startswith("ref: "):
        return content.removeprefix("ref: ").strip()
    if (head := git_output(root, "symbolic-ref", "--quiet", DEFAULT_BRANCH_HEAD)) is not None:
        return head.strip()
    return next((ref for ref in DEFAULT_BRANCH_FALLBACKS if ref_exists(root, ref)), None)


def content_edited(entry: str) -> bool:
    added, deleted, _ = entry.split("\t", 2)
    return (added, deleted) != UNCHANGED_LINE_COUNTS


def is_complete_history(root: Path) -> bool:
    git_dir = root / GIT_ENTRY
    if git_dir.is_dir() and not (git_dir / "shallow").exists():
        return True
    output = git_output(root, "rev-parse", "--is-shallow-repository")
    return output is not None and output.strip() == "false"


def edited_since_default_branch(root: Path, paths: Sequence[str] = ()) -> frozenset[str] | None:
    branch = default_branch(root) if is_complete_history(root) else None
    output = (
        None if branch is None else git_output(root, "diff", "--merge-base", branch, *EDITED_DIFF_OPTIONS, "--", *paths)
    )
    if output is None:
        return None
    return frozenset(entry.split("\t", 2)[2] for entry in output.split("\0") if entry and content_edited(entry))


def _resolve_diff_target(root: Path, base: str | None) -> tuple[str, ...] | None:
    if base is not None:
        if not ref_exists(root, base):
            return None
        merged = git_output(root, "merge-base", "HEAD", base)
        return (merged.strip() if merged is not None else base,)
    return ("HEAD",) if ref_exists(root, "HEAD") else ("--cached",)


def _diff_names(root: Path, base: str | None) -> list[str] | None:
    target = _resolve_diff_target(root, base)
    output = None if target is None else git_output(root, "diff", *CHANGED_DIFF_OPTIONS, *target, "--")
    return None if output is None else [name for name in output.split("\0") if name]


def changed_files(directory: Path, base: str | None = None) -> list[Path] | None:
    if (root := repository_root(directory)) is None:
        return None
    diffed, untracked = _diff_names(root, base), ls_files(root, "--others", "--exclude-standard")
    if diffed is None or untracked is None:
        return None
    return [file for name in sorted(set(diffed) | set(untracked)) if (file := root / name).is_file()]


def _unescape_git_path(quoted: str) -> str:
    def replace(match: re.Match[bytes]) -> bytes:
        return _GIT_ESCAPES.get(token := match.group(1)) or bytes([int(token, OCTAL_BASE)])

    return os.fsdecode(_GIT_ESCAPE_RE.sub(replace, os.fsencode(quoted)))


def _record_diff_file(root: Path, line: str, lines_by_file: dict[Path, set[int]]) -> Path | None:
    body = line.removeprefix("+++ ").rstrip("\t")
    if len(body) > 1 and body.startswith('"') and body.endswith('"'):
        body = _unescape_git_path(body[1:-1])
    if not body.startswith("b/"):
        return None
    target = root / body.removeprefix("b/")
    lines_by_file.setdefault(target, set())
    return target


def _record_hunk(match: re.Match[str], lines: set[int]) -> tuple[int, int]:
    old_count = 1 if match.group("old") is None else int(match.group("old"))
    start = int(match.group("start"))
    new_count = 1 if match.group("new") is None else int(match.group("new"))
    lines.update(range(start, start + new_count))
    return old_count, new_count


def _parse_unified_hunks(root: Path, patch: str) -> dict[Path, set[int]]:
    lines_by_file: dict[Path, set[int]] = {}
    current: Path | None = None
    in_header, old_rem, new_rem = True, 0, 0
    for line in patch.splitlines():
        if line.startswith("diff --git "):
            current, in_header, old_rem, new_rem = None, True, 0, 0
        elif in_header and line.startswith("+++ "):
            current = _record_diff_file(root, line, lines_by_file)
        elif current is not None and (match := HUNK_HEADER.match(line)) is not None:
            old_rem, new_rem = _record_hunk(match, lines_by_file[current])
            in_header = old_rem == 0 and new_rem == 0
        elif not in_header:
            old_rem -= line.startswith(("-", " "))
            new_rem -= line.startswith(("+", " "))
            in_header = old_rem <= 0 and new_rem <= 0
    return lines_by_file


def changed_line_ranges(directory: Path, base: str | None = None) -> dict[Path, set[int] | None] | None:
    root = repository_root(directory)
    target = None if root is None else _resolve_diff_target(root, base)
    if root is None or target is None:
        return None
    patch = git_output(root, *LINE_DIFF_OPTIONS, *target, "--")
    untracked = ls_files(root, "--others", "--exclude-standard")
    if patch is None or untracked is None:
        return None
    ranges: dict[Path, set[int] | None] = dict(_parse_unified_hunks(root, patch))
    ranges.update({file: None for name in untracked if (file := root / name).is_file()})
    return ranges
