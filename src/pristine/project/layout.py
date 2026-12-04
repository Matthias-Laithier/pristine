from pristine.project.repository.loading import MAKEFILE_NAMES, Project
from pristine.project.repository.makefile import COMPLETE_GATE, FAST_GATE
from pristine.project.repository.tools import Ecosystem
from pristine.reports.findings import Finding, Severity

CHECK_ID = "PROJ-1"
CONTRACT_TARGETS = ("dev", FAST_GATE, COMPLETE_GATE)


def missing_makefile(project: Project) -> list[Finding]:
    if project.makefile_path is not None:
        return []
    message = "no Makefile at the repository root; add one with the dev, check, and check-all targets"
    return [Finding(project.shown("."), 1, CHECK_ID, Severity.ERROR, message)]


def missing_contract_targets(project: Project) -> list[Finding]:
    if project.makefile is None:
        return []
    path = project.shown(project.makefile.path)
    return [
        Finding(path, 1, CHECK_ID, Severity.ERROR, f"the Makefile has no '{target}' target")
        for target in CONTRACT_TARGETS
        if target not in project.makefile.rules
    ]


def artifact_evidence(project: Project) -> str | None:
    if container_files := project.container_build_files():
        return f"container build file {container_files[0]}"
    manifest = project.root_manifest(Ecosystem.JAVASCRIPT)
    return f"'build' script in {manifest.path}" if manifest and "build" in manifest.scripts else None


def missing_build_target(project: Project) -> list[Finding]:
    if (
        project.makefile is None
        or "build" in project.makefile.rules
        or (evidence := artifact_evidence(project)) is None
    ):
        return []
    message = f"the project produces artifacts ({evidence}) but the Makefile has no 'build' target"
    return [Finding(project.shown(project.makefile.path), 1, CHECK_ID, Severity.WARNING, message)]


def component_makefiles(project: Project) -> list[Finding]:
    nested = [path for path in project.files_named(MAKEFILE_NAMES) if "/" in path]
    if not nested:
        return []
    message = f"component Makefiles found ({', '.join(nested)}); keep one Makefile at the repository root"
    return [Finding(project.shown(project.makefile_path or "."), 1, CHECK_ID, Severity.WARNING, message)]


CHECKS = (missing_makefile, missing_contract_targets, missing_build_target, component_makefiles)
