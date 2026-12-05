from dataclasses import dataclass

from pristine.project import automation
from pristine.project.commands.runners import hanging_reason, test_runner_calls
from pristine.project.repository.loading import Project
from pristine.project.repository.makefile import COMPLETE_GATE, FAST_GATE, reach
from pristine.project.repository.tools import Ecosystem
from pristine.reports.findings import Finding, Severity

CHECK_ID = "PROJ-2"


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


CHECKS = (complete_gate_runs_fast_gate, omitted_checks, interactive_test_runners)
