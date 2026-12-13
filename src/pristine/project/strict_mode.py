from collections.abc import Iterable

from pristine.contract.loading import load_contract
from pristine.contract.schema import ContractError
from pristine.project.automation import (
    CHECK_ID,
    FastGate,
    declares,
    every_project,
    fast_gate,
    is_configured,
    is_typescript,
)
from pristine.project.commands.shell import program_calls
from pristine.project.repository.loading import Project
from pristine.project.repository.tools import TOOLS, TOOLS_BY_NAME, Ecosystem, Role
from pristine.project.strictness.annotations.enforcement import python_annotations
from pristine.project.strictness.linting.checks import LINT_CHECKS
from pristine.project.strictness.python_strictness import PYTHON_PROBES
from pristine.project.strictness.strictness import Arguments, UnverifiedConfigError, unverified_finding
from pristine.project.strictness.typescript_strictness import TYPESCRIPT_PROBES, typescript_advisories
from pristine.reports.findings import Finding, Severity

PROBES = PYTHON_PROBES | TYPESCRIPT_PROBES
PROBED_NAMES = frozenset(PROBES)
APPLIES = {Ecosystem.PYTHON: every_project, Ecosystem.JAVASCRIPT: is_typescript}
BROAD_CONTRACT_EXCLUDES = frozenset(
    {"*", "**", "**/*.py", "**/*.ts", "**/*.tsx", "**/*.js", "src", "src/*", "src/**", "app", "app/*", "app/**"}
)


def gate_calls(commands: Iterable[str]) -> dict[str, Arguments]:
    grouped: dict[str, Arguments] = {}
    calls = (call for command in commands for call in program_calls(command, PROBED_NAMES))
    for name, arguments in calls:
        if TOOLS_BY_NAME[name].checks[Role.TYPE_CHECKER](arguments):
            grouped.setdefault(name, []).append(arguments)
    return grouped


def probed_checkers(
    project: Project, ecosystem: Ecosystem, gate: FastGate | None, calls: dict[str, Arguments]
) -> list[str]:
    manifest = project.root_manifest(ecosystem)
    if manifest is None or not APPLIES[ecosystem](project, project.manifests[ecosystem]):
        return []
    names = [name for name in PROBES if TOOLS_BY_NAME[name].ecosystem is ecosystem]
    runs = gate is not None and any(
        (tool.name, Role.TYPE_CHECKER) in gate.invocations for tool in TOOLS if tool.ecosystem is ecosystem
    )
    if runs:
        return [name for name in names if name in calls]
    declared = [name for name in names if declares(manifest, TOOLS_BY_NAME[name])]
    return declared or [name for name in names if is_configured(TOOLS_BY_NAME[name], [manifest], project.entries)]


def probe_finding(project: Project, name: str, calls: Arguments) -> Finding | None:
    probe = PROBES[name]
    try:
        shortfall = probe.check(project, calls)
    except UnverifiedConfigError as error:
        return unverified_finding(
            project, error.path, f"cannot verify that {probe.subject} type-checks in strict mode: {error.reason}"
        )
    if shortfall is None:
        return None
    message = f"{probe.subject} does not type-check in strict mode; {shortfall.fix}"
    return Finding(project.shown(shortfall.path), 1, CHECK_ID, Severity.ERROR, message)


def strict_type_checking(project: Project) -> list[Finding]:
    gate = fast_gate(project)
    calls = gate_calls(gate.commands if gate else ())
    names = [name for ecosystem in APPLIES for name in probed_checkers(project, ecosystem, gate, calls)]
    return list(
        dict.fromkeys(finding for name in names if (finding := probe_finding(project, name, calls.get(name, []))))
    )


def typescript_strict_advisories(project: Project) -> list[Finding]:
    manifest = project.root_manifest(Ecosystem.JAVASCRIPT)
    if manifest is None or not is_typescript(project, project.manifests[Ecosystem.JAVASCRIPT]):
        return []
    return [
        Finding(project.shown(path), 1, CHECK_ID, Severity.WARNING, message)
        for path, message in typescript_advisories(project)
    ]


def contract_exclude_shortfall(project: Project) -> list[Finding]:
    try:
        contract = load_contract(project.root)
    except ContractError:
        return []
    if contract.source_path is None:
        return []
    broad = [p for p in contract.exclude if p.strip().rstrip("/") in BROAD_CONTRACT_EXCLUDES]
    if not broad:
        return []
    msg = (
        f"pristine contract excludes broad source patterns ({', '.join(broad)}); "
        "restrict exclude to generated or vendored paths"
    )
    return [Finding(contract.source_path, 1, CHECK_ID, Severity.ERROR, msg)]


CHECKS = (
    strict_type_checking,
    typescript_strict_advisories,
    contract_exclude_shortfall,
    *LINT_CHECKS,
    python_annotations,
)
