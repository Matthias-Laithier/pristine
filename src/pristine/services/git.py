import os
import re
import shutil
import subprocess
from pathlib import Path

GIT_TIMEOUT_SECONDS = 30
GIT_ENTRY = ".git"
UNIGNORED_FILES = ("--cached", "--others", "--exclude-standard")
DEFAULT_BRANCH_HEAD = "refs/remotes/origin/HEAD"
DEFAULT_BRANCH_FALLBACKS = ("refs/remotes/origin/main", "refs/remotes/origin/master")
UNCHANGED_LINE_COUNTS = ("0", "0")
EDITED_DIFF_OPTIONS = (
    "--numstat",
    "-z",
    "--no-renames",
    "--no-textconv",
    "--ignore-all-space",
    "--ignore-blank-lines",
    "--diff-filter=M",
)
CHANGED_DIFF_OPTIONS = ("--name-only", "-z", "--diff-filter=ACMR")
HUNK_HEADER = re.compile(r"^@@ -\d+(?:,\d+)? \+(\d+)(?:,(\d+))? @@")


def git_output(directory: Path, *arguments: str) -> str | None:
    git = shutil.which("git")
    if git is None:
        return None
    try:
        result = subprocess.run(
            [git, "-C", str(directory), *arguments],
            capture_output=True,
            timeout=GIT_TIMEOUT_SECONDS,
            check=False,
        )
    except OSError, subprocess.SubprocessError:
        return None
    if result.returncode != 0:
        return None
    return os.fsdecode(result.stdout)


def ls_files(directory: Path, *options: str) -> list[str] | None:
    output = git_output(directory, "ls-files", *options, "-z")
    return None if output is None else [name for name in output.split("\0") if name]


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
    head = git_output(root, "symbolic-ref", "--quiet", DEFAULT_BRANCH_HEAD)
    if head is not None:
        return head.strip()
    return next((ref for ref in DEFAULT_BRANCH_FALLBACKS if ref_exists(root, ref)), None)


def content_edited(entry: str) -> bool:
    added, deleted, _ = entry.split("\t", 2)
    return (added, deleted) != UNCHANGED_LINE_COUNTS


def is_complete_history(root: Path) -> bool:
    output = git_output(root, "rev-parse", "--is-shallow-repository")
    return output is not None and output.strip() == "false"


def edited_since_default_branch(root: Path) -> frozenset[str] | None:
    branch = default_branch(root) if is_complete_history(root) else None
    base = None if branch is None else git_output(root, "merge-base", "HEAD", branch)
    if base is None:
        return None
    output = git_output(root, "diff", *EDITED_DIFF_OPTIONS, base.strip(), "--")
    if output is None:
        return None
    entries = [entry for entry in output.split("\0") if entry]
    return frozenset(entry.split("\t", 2)[2] for entry in entries if content_edited(entry))


def _resolve_diff_target(root: Path, base: str | None) -> tuple[str, ...] | None:
    if base is not None:
        if not ref_exists(root, base):
            return None
        merged = git_output(root, "merge-base", "HEAD", base)
        return (merged.strip() if merged is not None else base,)
    return ("HEAD",) if ref_exists(root, "HEAD") else ("--cached",)


def _diff_names(root: Path, base: str | None) -> list[str] | None:
    target = _resolve_diff_target(root, base)
    if target is None:
        return None
    output = git_output(root, "diff", *CHANGED_DIFF_OPTIONS, *target, "--")
    return None if output is None else [name for name in output.split("\0") if name]


def changed_files(directory: Path, base: str | None = None) -> list[Path] | None:
    root = repository_root(directory)
    if root is None:
        return None
    diffed = _diff_names(root, base)
    untracked = ls_files(root, "--others", "--exclude-standard")
    if diffed is None or untracked is None:
        return None
    names = sorted(set(diffed) | set(untracked))
    return [file for name in names if (file := root / name).is_file()]


def _parse_unified_hunks(root: Path, patch: str) -> dict[Path, set[int]]:
    lines_by_file: dict[Path, set[int]] = {}
    current: Path | None = None
    for line in patch.splitlines():
        if line.startswith("+++ b/"):
            current = root / line.removeprefix("+++ b/")
            lines_by_file.setdefault(current, set())
        elif current is not None and (match := HUNK_HEADER.match(line)) is not None:
            start = int(match.group(1))
            count = 1 if match.group(2) is None else int(match.group(2))
            lines_by_file[current].update(range(start, start + count))
    return lines_by_file


def changed_line_ranges(directory: Path, base: str | None = None) -> dict[Path, set[int] | None] | None:
    root = repository_root(directory)
    target = None if root is None else _resolve_diff_target(root, base)
    if root is None or target is None:
        return None
    patch = git_output(
        root,
        "-c",
        "core.quotePath=false",
        "diff",
        "-U0",
        "--no-color",
        "--no-ext-diff",
        "--src-prefix=a/",
        "--dst-prefix=b/",
        "--diff-filter=ACMR",
        *target,
        "--",
    )
    untracked = ls_files(root, "--others", "--exclude-standard")
    if patch is None or untracked is None:
        return None
    ranges: dict[Path, set[int] | None] = dict(_parse_unified_hunks(root, patch))
    for name in untracked:
        if (file := root / name).is_file():
            ranges[file] = None
    return ranges
