from pristine.project.automation import CHECK_ID, fast_gate
from pristine.project.commands.shell import program_calls, words_of
from pristine.project.repository.loading import Project
from pristine.project.repository.tools import Ecosystem
from pristine.project.strictness.annotations.mypy import mypy_annotations
from pristine.project.strictness.annotations.ruff import ruff_annotations
from pristine.project.strictness.strictness import UnverifiedConfigError, unverified_finding
from pristine.reports.findings import Finding, Severity

PROBES = {"mypy": mypy_annotations, "ruff": ruff_annotations}
NAMES = frozenset(PROBES)
FIX = "run strict mypy or Ruff with ANN001/002/003/201/202/204/205/206 in make check, without annotation suppressions"
UNSUPPORTED_SHELL_WORDS = frozenset({"|", "||", ";", "&", "cd"})
UNSUPPORTED_MAKE_TARGETS = frozenset({".IGNORE", ".ONESHELL"})


def verify_shell_context(command: str) -> None:
    words = words_of(command)
    if command.lstrip().startswith("-") or not UNSUPPORTED_SHELL_WORDS.isdisjoint(words):
        raise UnverifiedConfigError("Makefile", "annotation command shell context may bypass enforcement")
    if any("$" in word or ("=" in word and not word.startswith("--")) for word in words):
        raise UnverifiedConfigError("Makefile", "annotation command uses dynamic values or environment overrides")
    if any(word.partition("=")[0] in {"--directory", "-C"} for word in words):
        raise UnverifiedConfigError("Makefile", "annotation command changes its working directory")


def eligible_calls(command: str) -> list[tuple[str, list[str]]]:
    return [
        (name, arguments)
        for name, arguments in program_calls(command, NAMES)
        if name != "ruff" or arguments[:1] == ["check"]
    ]


def _ignored_recipes(project: Project) -> frozenset[str]:
    makefile = project.makefile
    if makefile is None:
        return frozenset[str]()
    if not UNSUPPORTED_MAKE_TARGETS.isdisjoint(makefile.special_targets) or "SHELL" in makefile.variables:
        raise UnverifiedConfigError(makefile.path, "Makefile shell or error-handling directives need review")
    return frozenset(
        makefile.expand(recipe) for rule in makefile.rules.values() for recipe in rule.ignored_error_commands
    )


def command_shortfall(
    project: Project, command: str, calls: list[tuple[str, list[str]]], ignored: frozenset[str]
) -> str | None:
    verify_shell_context(command)
    if command in ignored:
        raise UnverifiedConfigError("Makefile", "annotation recipe ignores errors with the '-' prefix")
    shortfalls = [PROBES[name](project, arguments) for name, arguments in calls]
    if None in shortfalls:
        return None
    return "; ".join(s for s in shortfalls if s is not None) or "no annotation-enforcing invocation"


def _evaluate_command(
    project: Project, command: str, calls: list[tuple[str, list[str]]], ignored: frozenset[str]
) -> tuple[str | None, UnverifiedConfigError | None]:
    try:
        return command_shortfall(project, command, calls, ignored), None
    except UnverifiedConfigError as error:
        return None, error


def _evaluate_candidates(
    project: Project, candidates: list[tuple[str, list[tuple[str, list[str]]]]]
) -> tuple[bool, list[str], UnverifiedConfigError | None]:
    if not candidates:
        return False, [], None
    try:
        ignored = _ignored_recipes(project)
    except UnverifiedConfigError as error:
        return False, [], error
    shortfalls: list[str] = []
    first_error: UnverifiedConfigError | None = None
    for command, calls in candidates:
        shortfall, error = _evaluate_command(project, command, calls, ignored)
        if error is not None:
            first_error = first_error or error
        elif shortfall is None:
            return True, [], None
        else:
            shortfalls.append(shortfall)
    return False, shortfalls, first_error


def python_annotations(project: Project) -> list[Finding]:
    manifest = project.root_manifest(Ecosystem.PYTHON)
    gate = fast_gate(project)
    if manifest is None or gate is None:
        return []
    candidates = [
        (command, calls)
        for command in gate.commands
        if (calls := eligible_calls(command)) or not NAMES.isdisjoint(words_of(command))
    ]
    enforced, shortfalls, error = _evaluate_candidates(project, candidates)
    if enforced:
        return []
    if error is not None:
        message = f"cannot verify that make check enforces explicit Python annotations: {error.reason}; {FIX}"
        return [unverified_finding(project, error.path, message)]
    detail = "; ".join(dict.fromkeys(shortfalls)) or "no annotation-enforcing invocation"
    message = f"make check does not enforce explicit Python annotations: {detail}; {FIX}"
    return [Finding(project.shown(gate.rule.path), gate.rule.line, CHECK_ID, Severity.ERROR, message)]
