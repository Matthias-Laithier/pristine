import argparse
from importlib.metadata import version
from pathlib import Path

from pristine.cli.help import (
    AUDIT_DESCRIPTION,
    CHECK_DESCRIPTION,
    CHECKS_DESCRIPTION,
    DESCRIPTION,
    GUIDE_DESCRIPTION,
    PROJECT_DESCRIPTION,
)


def parser() -> argparse.ArgumentParser:
    root = argparse.ArgumentParser(prog="pristine", description=DESCRIPTION)
    root.add_argument("--version", action="version", version=f"%(prog)s {version('pristine')}")
    commands = root.add_subparsers(dest="command", required=True)
    add_check_command(commands)
    project = commands.add_parser(
        "project", help="check the repository tooling contract (PROJ-1 to PROJ-4)", description=PROJECT_DESCRIPTION
    )
    project.add_argument("path", nargs="?", default=Path("."), type=Path, help="repository root, default '.'")
    add_filter_options(project)
    add_report_options(project)
    add_audit_command(commands)
    add_architecture_commands(commands)
    commands.add_parser("guide", help="print the short implementation guide", description=GUIDE_DESCRIPTION)
    checks = commands.add_parser("checks", help="list executable checks", description=CHECKS_DESCRIPTION)
    checks.add_argument(
        "filters", nargs="*", metavar="ID", help="optional check IDs (e.g. SAFE-8) or group prefixes (e.g. SAFE)"
    )
    checks.add_argument("--json", action="store_true", help="print check metadata as JSON")
    return root


def add_check_command(commands: argparse._SubParsersAction[argparse.ArgumentParser]) -> None:
    check = commands.add_parser("check", help="check files and directories", description=CHECK_DESCRIPTION)
    check.add_argument("paths", nargs="*", type=Path, help="files or directories to check")
    add_check_scope_options(check)
    check.add_argument(
        "--jobs",
        type=positive_count,
        default=None,
        metavar="N",
        help="run at most N worker processes, at least 1; default: half the CPU cores, at least 1",
    )
    check.add_argument(
        "--no-cache",
        action="store_true",
        help="check every file again instead of reusing results of unchanged files from .pristine_cache/",
    )
    check.add_argument("--context", action="store_true", help="include the offending source line with each finding")
    add_baseline_and_triage_options(check)
    add_filter_options(check)
    add_report_options(check)


def add_baseline_and_triage_options(check: argparse.ArgumentParser) -> None:
    check.add_argument(
        "--baseline",
        type=Path,
        default=None,
        metavar="FILE",
        help="suppress findings already recorded in a ratchet baseline JSON file and fail on new findings or suppression creep",
    )
    check.add_argument(
        "--prune-baseline",
        action="store_true",
        help="with --baseline FILE, monotonically remove resolved entries and lower max_suppressions",
    )
    check.add_argument(
        "--triage",
        choices=("density", "topo"),
        default="density",
        help="triage ordering: 'density' (distinct checks, then path) or 'topo' (dependency foundations first)",
    )


def add_check_scope_options(check: argparse.ArgumentParser) -> None:
    scope = check.add_mutually_exclusive_group()
    scope.add_argument(
        "--changed",
        action="store_true",
        help="check files modified in the git working tree or index plus untracked files",
    )
    scope.add_argument(
        "--diff",
        metavar="REF",
        help="check files changed relative to git REF (merge-base with HEAD to working tree) plus untracked files",
    )
    check.add_argument(
        "--diff-lines",
        action="store_true",
        help="with --changed or --diff REF, report only findings on added or modified lines (and all lines of new files)",
    )
    check.add_argument(
        "--exclude",
        action="append",
        default=[],
        metavar="GLOB",
        help="skip paths matching this glob, relative to the working directory; '**' crosses directories, and a "
        "directory pattern such as 'vendor' skips everything under it; repeat for several patterns",
    )


def add_filter_options(command: argparse.ArgumentParser) -> None:
    command.add_argument(
        "--only",
        action="append",
        default=[],
        metavar="ID",
        help="report only findings matching this check ID or group prefix (e.g. SAFE-14 or TEST); repeat for several",
    )
    command.add_argument(
        "--fail-on-warning",
        action="store_true",
        help="exit with code 1 when warnings are reported",
    )


def positive_count(text: str) -> int:
    count = int(text)
    if count < 1:
        raise argparse.ArgumentTypeError(f"must be at least 1, got {count}")
    return count


def add_audit_command(commands: argparse._SubParsersAction[argparse.ArgumentParser]) -> None:
    audit = commands.add_parser(
        "audit", help="audit resolved dependencies with optional OSV-Scanner", description=AUDIT_DESCRIPTION
    )
    audit.add_argument(
        "path", type=Path, metavar="PATH", help="uv.lock or directory containing a root uv.lock; no recursion"
    )
    add_report_options(audit)


def add_architecture_commands(commands: argparse._SubParsersAction[argparse.ArgumentParser]) -> None:
    impact = commands.add_parser("impact", help="compute reverse blast radius and affected tests for changed files")
    impact.add_argument("paths", nargs="*", type=Path, help="files or directories to trace")
    scope = impact.add_mutually_exclusive_group()
    scope.add_argument("--changed", action="store_true", help="trace git-modified and untracked files")
    scope.add_argument("--diff", metavar="REF", help="trace files changed relative to git REF")
    impact.add_argument("--tests-only", action="store_true", help="print only affected test file paths")
    impact.add_argument("--max-blast-radius", type=int, default=None, metavar="PCT", help="exit 1 above PCT%%")
    impact.add_argument("--json", action="store_true", help="print JSON output")

    atlas = commands.add_parser("map", help="print a deterministic architectural atlas of the repository")
    atlas.add_argument("path", nargs="?", default=Path("."), type=Path, help="repository root, default '.'")
    atlas.add_argument("--json", action="store_true", help="print JSON output")

    init = commands.add_parser("init", help="infer a starter pristine.toml contract from the repository")
    init.add_argument("path", nargs="?", default=Path("."), type=Path, help="repository root, default '.'")
    init.add_argument("--write", action="store_true", help="write pristine.toml to disk")
    init.add_argument("--force", action="store_true", help="overwrite an existing pristine.toml")

    baseline = commands.add_parser(
        "baseline", help="capture current findings and suppression count into a monotonic ratchet baseline"
    )
    baseline.add_argument("paths", nargs="*", default=[Path(".")], type=Path, help="files or directories, default '.'")
    baseline.add_argument("--write", type=Path, default=None, metavar="FILE", help="write baseline JSON to FILE")
    baseline.add_argument("--exclude", action="append", default=[], metavar="GLOB", help="skip paths matching GLOB")
    baseline.add_argument("--jobs", type=positive_count, default=None, metavar="N", help="worker process limit")
    baseline.add_argument("--no-cache", action="store_true", help="bypass .pristine_cache/")


def add_report_options(command: argparse.ArgumentParser) -> None:
    command.add_argument("--json", action="store_true", help="print a JSON report instead of text lines")
    command.add_argument(
        "--max",
        type=positive_count,
        metavar="N",
        help="print at most N findings, then a line counting the omitted ones; the summary still counts every "
        "finding, and --json truncates the findings list and reports the rest as summary.omitted; default: all",
    )
