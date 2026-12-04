from collections import defaultdict
from dataclasses import replace
from pathlib import PurePosixPath

from pristine.checks.core.placement.directory_grouping.buckets import vague_buckets
from pristine.checks.core.placement.directory_grouping.file_count import crowded_directories
from pristine.checks.core.placement.directory_grouping.layout import (
    CHECK_ID,
    code_files_by_directory,
    grouped_directories,
    holds_generated_code,
)
from pristine.checks.core.placement.directory_grouping.single_file import single_file_folders
from pristine.checks.definitions import PathCheck
from pristine.imports.repository import with_repository_files
from pristine.reports.findings import Finding


def _anchor_finding(finding: Finding, checked_by_dir: dict[PurePosixPath, list[str]]) -> Finding:
    parent = PurePosixPath(finding.path).parent
    checked = checked_by_dir[parent]
    return finding if finding.path in checked else replace(finding, path=min(checked))


def check_directory_grouping(paths: list[str]) -> list[Finding]:
    checked_by_dir: dict[PurePosixPath, list[str]] = defaultdict(list)
    for path in paths:
        checked_by_dir[PurePosixPath(path).parent].append(path)
    directories = code_files_by_directory(with_repository_files(paths))
    grouped = grouped_directories(directories)
    findings = [*crowded_directories(directories), *single_file_folders(grouped), *vague_buckets(grouped)]
    return [
        _anchor_finding(finding, checked_by_dir)
        for finding in findings
        if PurePosixPath(finding.path).parent in checked_by_dir
        and not holds_generated_code(directories[PurePosixPath(finding.path).parent])
    ]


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
