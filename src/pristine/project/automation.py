from collections.abc import Callable, Iterable
from dataclasses import dataclass
from fnmatch import fnmatchcase

from pristine.project.commands.shell import guarded_program_calls, program_calls, with_package_scripts
from pristine.project.repository.loading import Project
from pristine.project.repository.makefile import FAST_GATE, reach
from pristine.project.repository.makefile_syntax import Rule
from pristine.project.repository.manifests import Manifest
from pristine.project.repository.tools import TOOLS, TOOLS_BY_NAME, Ecosystem, Role, Tool
from pristine.reports.findings import Finding, Severity

CHECK_ID = "PROJ-3"
TYPESCRIPT_CONFIG = "tsconfig.json"
TOOL_NAMES = frozenset(TOOLS_BY_NAME)
GLOB_CHARS = frozenset("*?[")
RUN_DESCRIPTIONS = {
    Role.FORMATTER: "the formatter in check mode, verifying formatting without rewriting files",
    Role.LINTER: "the linter",
    Role.TYPE_CHECKER: "the type checker",
    Role.ARCHITECTURE: "the architecture contract checker",
}

type Invocation = tuple[str, Role]


@dataclass(frozen=True)
class Requirement:
    ecosystem: Ecosystem
    role: Role
    applies: Callable[[Project, list[Manifest]], bool]


def every_project(_: Project, __: list[Manifest]) -> bool:
    return True


def is_typescript(project: Project, manifests: list[Manifest]) -> bool:
    return (
        TYPESCRIPT_CONFIG in project.entries
        or any("typescript" in manifest.dependencies for manifest in manifests)
        or TYPESCRIPT_CONFIG in project.file_names
    )


def declares(manifest: Manifest, tool: Tool) -> bool:
    return not tool.packages.isdisjoint(manifest.dependencies) or not tool.settings_keys.isdisjoint(manifest.settings)


def _matches_config(pattern: str, file_names: frozenset[str]) -> bool:
    return pattern in file_names if GLOB_CHARS.isdisjoint(pattern) else any(fnmatchcase(n, pattern) for n in file_names)


def is_configured(tool: Tool, manifests: list[Manifest], file_names: frozenset[str]) -> bool:
    return any(_matches_config(p, file_names) for p in tool.config_files) or any(declares(m, tool) for m in manifests)


def has_architecture_contract(project: Project, manifests: list[Manifest]) -> bool:
    return any(is_configured(tool, manifests, project.file_names) for tool in TOOLS if Role.ARCHITECTURE in tool.checks)


REQUIREMENTS = (
    Requirement(Ecosystem.PYTHON, Role.FORMATTER, every_project),
    Requirement(Ecosystem.PYTHON, Role.LINTER, every_project),
    Requirement(Ecosystem.PYTHON, Role.TYPE_CHECKER, every_project),
    Requirement(Ecosystem.JAVASCRIPT, Role.FORMATTER, every_project),
    Requirement(Ecosystem.JAVASCRIPT, Role.LINTER, every_project),
    Requirement(Ecosystem.JAVASCRIPT, Role.TYPE_CHECKER, is_typescript),
    Requirement(Ecosystem.PYTHON, Role.ARCHITECTURE, has_architecture_contract),
    Requirement(Ecosystem.JAVASCRIPT, Role.ARCHITECTURE, has_architecture_contract),
)


@dataclass(frozen=True)
class FastGate:
    rule: Rule
    direct_commands: tuple[str, ...]
    commands: tuple[str, ...]
    invocations: frozenset[Invocation]


def invocations(commands: Iterable[str]) -> frozenset[Invocation]:
    return frozenset(
        (name, role)
        for command in commands
        for name, arguments in (*program_calls(command, TOOL_NAMES), *guarded_program_calls(command, TOOL_NAMES))
        for role, test in TOOLS_BY_NAME[name].checks.items()
        if test(arguments)
    )


def fast_gate(project: Project) -> FastGate | None:
    if FAST_GATE in project.cache:
        cached = project.cache[FAST_GATE]
        return cached if isinstance(cached, FastGate) else None
    makefile = project.makefile
    gate: FastGate | None = None
    if makefile is not None and FAST_GATE in makefile.rules:
        js = project.root_manifest(Ecosystem.JAVASCRIPT)
        direct = reach(makefile, FAST_GATE).commands
        commands = with_package_scripts(direct, js.scripts if js else {})
        gate = FastGate(makefile.rules[FAST_GATE], direct, tuple(commands), invocations(commands))
    project.cache[FAST_GATE] = gate
    return gate


def unmet(project: Project, requirement: Requirement, gate: FastGate | None) -> list[Finding]:
    manifest = project.root_manifest(requirement.ecosystem)
    manifests = project.manifests[requirement.ecosystem]
    if manifest is None or not requirement.applies(project, manifests):
        return []
    candidates = [tool for tool in TOOLS if tool.ecosystem is requirement.ecosystem and requirement.role in tool.checks]
    if gate and any((tool.name, requirement.role) in gate.invocations for tool in candidates):
        return []
    configured = [tool.name for tool in candidates if is_configured(tool, manifests, project.file_names)]
    if not configured:
        names = ", ".join(tool.name for tool in candidates)
        message = (
            f"no {requirement.ecosystem} {requirement.role} configured; declare one of {names} and run it in make check"
        )
        return [Finding(project.shown(manifest.path), 1, CHECK_ID, Severity.ERROR, message)]
    if gate is None:
        return []
    message = f"make check does not run {RUN_DESCRIPTIONS[requirement.role]} (configured: {', '.join(configured)})"
    return [Finding(project.shown(gate.rule.path), gate.rule.line, CHECK_ID, Severity.ERROR, message)]


def automated_quality_checks(project: Project) -> list[Finding]:
    gate = fast_gate(project)
    return [finding for requirement in REQUIREMENTS for finding in unmet(project, requirement, gate)]


CHECKS = (automated_quality_checks,)
