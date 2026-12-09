from pathlib import Path

from pristine.contract.loading import load_contract, matches_glob
from pristine.contract.schema import ContractError, RepoContract
from pristine.project import automation, gates, installs, layout, lockfiles, runtimes, strict_mode
from pristine.project.repository.loading import Project, load_project
from pristine.reports.findings import Finding, FindingKind, Severity
from pristine.reports.outcomes import Checked, Outcome, Unchecked
from pristine.reports.report import Report, build_report

CHECK_GROUPS = (
    ("PROJ-1", "Makefile Contract", "Root Makefile targets and component Makefile locations.", layout.CHECKS),
    ("PROJ-2", "Verification Gates", "The complete gate includes the fast gate.", gates.CHECKS),
    (
        "PROJ-3",
        "Static Analysis",
        "Supported formatter, lint, type-checker configuration and gate commands.",
        (*automation.CHECKS, *strict_mode.CHECKS),
    ),
    (
        "PROJ-4",
        "Reproducible Dependencies",
        "Supported lockfiles, frozen installs and runtime declarations.",
        (*lockfiles.CHECKS, *installs.CHECKS, *runtimes.CHECKS),
    ),
)
PROJECT_CHECKS = tuple(check for _, _, _, checks in CHECK_GROUPS for check in checks)


def _contract_globs(contract: RepoContract) -> list[tuple[str, str]]:
    globs: list[tuple[str, str]] = []
    for boundary in contract.boundaries:
        globs.append(("boundaries.from", boundary.source))
        globs.extend(("boundaries.forbid", pattern) for pattern in boundary.forbid)
    globs.extend(("isolated", pattern) for pattern in contract.isolated)
    for rule in contract.ownership:
        globs.extend(("ownership.only_in", pattern) for pattern in rule.only_in)
    return list(dict.fromkeys(globs))


def _stale_contract_globs(project: Project, contract: RepoContract) -> list[Finding]:
    if contract.source_path is None or not project.files or contract.root_dir != project.root.as_posix():
        return []
    return [
        Finding(
            contract.source_path,
            1,
            "PROJ-3",
            Severity.WARNING,
            f"stale contract glob '{pattern}' in {section} matches no files in the repository",
        )
        for section, pattern in _contract_globs(contract)
        if not any(matches_glob(file, pattern) for file in project.files)
    ]


def inspect_project(directory: Path) -> Report:
    project = load_project(directory)
    findings = [finding for check in PROJECT_CHECKS for finding in check(project)]
    try:
        contract = load_contract(directory)
    except ContractError as error:
        findings.append(Finding(error.path, 1, "PROJ-3", Severity.ERROR, error.message, FindingKind.VERIFICATION))
    else:
        findings.extend(_stale_contract_globs(project, contract))
    reader = project.reader
    checked: dict[str, Outcome] = {project.shown(path): Checked([]) for path in reader.checked}
    unchecked = {project.shown(path): Unchecked(reason) for path, reason in reader.unchecked.items()}
    return build_report(checked | unchecked, findings)
