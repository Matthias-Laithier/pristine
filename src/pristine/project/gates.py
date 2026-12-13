from dataclasses import dataclass

from pristine.project import automation
from pristine.project.commands.runners import hanging_reason, test_runner_calls
from pristine.project.commands.shell import command_swallows_failure, guarded_program_calls, program_calls
from pristine.project.repository.loading import Project
from pristine.project.repository.makefile import COMPLETE_GATE, FAST_GATE, reach
from pristine.project.repository.tools import Ecosystem, subcommand
from pristine.reports.findings import Finding, Severity

CHECK_ID = "PROJ-2"
PRISTINE_PROGRAMS = frozenset({"pristine", "pristine-cli"})
PRISTINE_CHECK = subcommand("check", "project")
MISSING_PRISTINE_MESSAGE = (
    "make check does not run pristine; invoke 'pristine check' or 'pristine project' in make check"
)
SWALLOWED_GATE_MESSAGE = (
    "make check swallows a non-zero exit code (leading '-' or '|| true' / '|| :' / '|| exit 0'); "
    "let every gate check fail the build"
)


@dataclass(frozen=True)
class DeclaredChecks:
    path: str
    line: int
    source: str
    invocations: frozenset[automation.Invocation]


def complete_gate_runs_fast_gate(project: Project) -> list[Finding]:
    makefile = project.makefile
    if makefile is None or COMPLETE_GATE not in makefile.rules or FAST_GATE not in makefile.rules:
        return []
    if FAST_GATE in reach(makefile, COMPLETE_GATE).targets:
        return []
    rule = makefile.rules[COMPLETE_GATE]
    message = (
        f"'{COMPLETE_GATE}' does not run '{FAST_GATE}'; list it as a prerequisite "
        f"('{COMPLETE_GATE}: {FAST_GATE} ...') or call '$(MAKE) {FAST_GATE}' in its recipe"
    )
    return [Finding(project.shown(rule.path), rule.line, CHECK_ID, Severity.ERROR, message)]


def declared_checks(project: Project) -> list[DeclaredChecks]:
    makefile = project.makefile
    if makefile is None:
        return []
    targets = [
        DeclaredChecks(
            project.shown(rule.path),
            rule.line,
            f"Makefile target '{name}'",
            automation.invocations(makefile.expand(line) for line in rule.recipe),
        )
        for name, rule in makefile.rules.items()
    ]
    manifest = project.root_manifest(Ecosystem.JAVASCRIPT)
    if manifest is not None:
        path = project.shown(manifest.path)
        targets.extend(
            DeclaredChecks(path, 1, f"package script '{name}'", automation.invocations((body,)))
            for name, body in manifest.scripts.items()
        )
    return [checks for checks in targets if checks.invocations]


def omitted_checks(project: Project) -> list[Finding]:
    gate = automation.fast_gate(project)
    if gate is None:
        return []
    return [
        Finding(
            declared.path,
            declared.line,
            CHECK_ID,
            Severity.ERROR,
            f"make check does not run the configured {name} {role} declared in {declared.source}",
        )
        for declared in declared_checks(project)
        for name, role in sorted(declared.invocations - gate.invocations, key=lambda item: (item[0], item[1].value))
    ]


def interactive_test_runners(project: Project) -> list[Finding]:
    gate = automation.fast_gate(project)
    if gate is None:
        return []
    manifest = project.root_manifest(Ecosystem.JAVASCRIPT)
    calls = test_runner_calls(gate.direct_commands, manifest.scripts if manifest else {})
    reasons = dict.fromkeys(reason for call in calls if (reason := hanging_reason(call)) is not None)
    path = project.shown(gate.rule.path)
    return [Finding(path, gate.rule.line, CHECK_ID, Severity.ERROR, reason) for reason in reasons]


def pristine_in_fast_gate(project: Project) -> list[Finding]:
    gate = automation.fast_gate(project)
    if gate is None:
        return []
    calls = (
        arguments
        for command in gate.commands
        for _, arguments in (
            *program_calls(command, PRISTINE_PROGRAMS),
            *guarded_program_calls(command, PRISTINE_PROGRAMS),
        )
    )
    if any(PRISTINE_CHECK(arguments) for arguments in calls):
        return []
    return [Finding(project.shown(gate.rule.path), gate.rule.line, CHECK_ID, Severity.ERROR, MISSING_PRISTINE_MESSAGE)]


def swallowed_gate_failures(project: Project) -> list[Finding]:
    gate = automation.fast_gate(project)
    if gate is None or not any(command_swallows_failure(cmd) for cmd in gate.commands):
        return []
    return [Finding(project.shown(gate.rule.path), gate.rule.line, CHECK_ID, Severity.ERROR, SWALLOWED_GATE_MESSAGE)]


CHECKS = (
    complete_gate_runs_fast_gate,
    omitted_checks,
    interactive_test_runners,
    swallowed_gate_failures,
    pristine_in_fast_gate,
)
