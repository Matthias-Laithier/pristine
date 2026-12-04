from collections import defaultdict
from pathlib import PurePosixPath

from pristine.files.path_roles import is_test_path
from pristine.project.repository.loading import Project
from pristine.reports.findings import Finding, FindingKind, Severity
from pristine.services.git import tracked_files

CHECK_ID = "PROJ-4"
FIRST_LINE = 1
MIN_CONFLICTING_LOCKFILES = 2
JS_CONFLICTING_LOCKFILES = frozenset(
    {
        "package-lock.json",
        "npm-shrinkwrap.json",
        "pnpm-lock.yaml",
        "yarn.lock",
        "bun.lock",
        "bun.lockb",
    }
)
LOCKFILES = {
    "pyproject.toml": ("uv.lock", "poetry.lock", "pdm.lock", "pylock.toml"),
    "package.json": (
        "package-lock.json",
        "npm-shrinkwrap.json",
        "pnpm-lock.yaml",
        "yarn.lock",
        "bun.lock",
        "bun.lockb",
    ),
}


def missing_lockfile(project: Project, manifest: str, container_file: str) -> Finding:
    message = (
        f"deployable application (container build file {container_file}) has no committed lockfile for {manifest}; "
        f"commit one of {', '.join(LOCKFILES[manifest])}"
    )
    return Finding(project.shown(manifest), FIRST_LINE, CHECK_ID, Severity.WARNING, message)


def uncommitted_lockfiles(project: Project) -> list[Finding]:
    container_files = project.container_build_files()
    manifests = [manifest for manifest in LOCKFILES if manifest in project.entries]
    if not container_files or not manifests:
        return []
    findings: list[Finding] = []
    tracked = tracked_files(project.root)
    if tracked is None:
        message = "cannot verify that the lockfile is committed: 'git ls-files' failed, so this is not a readable git repository"
        findings.append(
            Finding(
                project.shown(manifests[0]),
                FIRST_LINE,
                CHECK_ID,
                Severity.WARNING,
                message,
                FindingKind.VERIFICATION,
            )
        )
        return findings
    findings.extend(
        missing_lockfile(project, manifest, container_files[0])
        for manifest in manifests
        if tracked.isdisjoint(LOCKFILES[manifest])
    )
    return findings


def js_lockfiles_by_directory(project: Project) -> dict[str, list[str]]:
    discovered = {
        path
        for path in project.files
        if (pure := PurePosixPath(path)).name in JS_CONFLICTING_LOCKFILES and not is_test_path(pure)
    }
    root_entries = {
        entry for entry in project.entries if entry in JS_CONFLICTING_LOCKFILES and project.reader.is_local_file(entry)
    }
    by_directory: dict[str, list[str]] = defaultdict(list)
    for path in sorted(discovered | root_entries):
        by_directory[PurePosixPath(path).parent.as_posix()].append(path)
    return by_directory


def conflicting_lockfiles(project: Project) -> list[Finding]:
    return [
        Finding(
            project.shown(paths[0]),
            FIRST_LINE,
            CHECK_ID,
            Severity.ERROR,
            f"conflicting JavaScript lockfiles ({', '.join(paths)}); keep a single package manager lockfile",
        )
        for _, paths in sorted(js_lockfiles_by_directory(project).items())
        if len(paths) >= MIN_CONFLICTING_LOCKFILES
    ]


CHECKS = (uncommitted_lockfiles, conflicting_lockfiles)
