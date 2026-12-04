import re
from collections.abc import Iterable, Mapping
from dataclasses import dataclass

from pristine.project.commands.scripts import SCRIPT_RUNNERS, invoked_script
from pristine.project.commands.shell import command_segments, positionals, program_name
from pristine.project.commands.wrapper_options import WRAPPERS
from pristine.project.commands.wrappers import wrapper_child

ENV_ASSIGNMENT = re.compile(r"^([A-Za-z_][A-Za-z0-9_]*)=(.*)$")
ENV_WRAPPERS = frozenset({"env", "cross-env"})
CI_TRUTHY = frozenset({"true", "1"})
TEST_RUNNERS = frozenset({"vitest", "jest"})
EXEC_WRAPPERS = frozenset({"pnpx", "bunx"})
EXEC_PACKAGE_OPTIONS = frozenset({"-p", "--package"})
RUNNER_EXEC_SUBCOMMANDS = frozenset({"exec", "dlx", "x"})
FORWARDED_ARGS_MARKER = "--"
FORWARDING_RUNNERS = frozenset({"pnpm", "yarn", "bun"})
VITEST_SAFE_FLAGS = frozenset({"--run", "--run=true", "--watch=false", "--no-watch", "--version", "-v", "--help", "-h"})
VITEST_SAFE_SUBCOMMANDS = frozenset({"run", "list"})
VITEST_WATCH_ENABLE = frozenset({"--watch", "--watch=true", "--run=false"})
VITEST_WATCH_DISABLE = frozenset({"--watch=false", "--no-watch"})
JEST_WATCH_FLAGS = frozenset({"--watch", "--watch=true"})
JEST_WATCH_DISABLE_FLAGS = frozenset({"--watch=false", "--no-watch"})
JEST_WATCH_ALL_FLAGS = frozenset({"--watchAll", "--watchAll=true"})
JEST_WATCH_ALL_DISABLE_FLAGS = frozenset({"--watchAll=false", "--no-watchAll"})
VITEST_HANG_MESSAGE = (
    "make check runs vitest without 'run', '--run', or CI=true/CI=1, "
    "which launches interactive watch mode and can hang automated runs"
)
JEST_HANG_MESSAGE = (
    "make check runs jest in watch mode (--watch/--watchAll), "
    "which hangs automated runs; remove watch flags or pass --watchAll=false"
)
OPTION_WITH_VALUE_STEP = 2


@dataclass(frozen=True)
class TestRunnerCall:
    name: str
    arguments: tuple[str, ...]
    ci_enabled: bool


def strip_env_prefix(words: list[str]) -> tuple[dict[str, str], list[str]]:
    env: dict[str, str] = {}
    index = 0
    while index < len(words):
        word = words[index]
        if program_name(word) in ENV_WRAPPERS:
            index += 1
        elif match := ENV_ASSIGNMENT.match(word):
            env[match[1]] = match[2]
            index += 1
        else:
            break
    return env, words[index:]


def unwrap_exec_wrapper(arguments: list[str]) -> tuple[str, list[str]] | None:
    index = 0
    while index < len(arguments):
        argument = arguments[index]
        if argument in EXEC_PACKAGE_OPTIONS:
            index += OPTION_WITH_VALUE_STEP
        elif argument.startswith("-"):
            index += 1
        else:
            child = program_name(argument)
            return (child, arguments[index + 1 :]) if child in TEST_RUNNERS else None
    return None


def unwrap_script_runner_exec(arguments: list[str]) -> tuple[str, list[str]] | None:
    index = 0
    while index < len(arguments) and arguments[index].startswith("-") and arguments[index] != FORWARDED_ARGS_MARKER:
        index += 1
    if index < len(arguments) and arguments[index] in RUNNER_EXEC_SUBCOMMANDS:
        index += 1
    if index < len(arguments) and arguments[index] == FORWARDED_ARGS_MARKER:
        index += 1
    if index >= len(arguments):
        return None
    child = program_name(arguments[index])
    return (child, arguments[index + 1 :]) if child in TEST_RUNNERS else None


def unwrap_wrapper_child(name: str, arguments: list[str]) -> tuple[str, list[str]] | None:
    child = wrapper_child(name, arguments)
    if child is None or not child:
        return None
    target = program_name(child[0])
    return (target, child[1:]) if target in TEST_RUNNERS else None


def unwrap_test_runner(words: list[str]) -> tuple[str, list[str]] | None:
    if not words:
        return None
    name, arguments = program_name(words[0]), words[1:]
    if name in TEST_RUNNERS:
        return name, arguments
    if name in WRAPPERS:
        return unwrap_wrapper_child(name, arguments)
    if name in EXEC_WRAPPERS:
        return unwrap_exec_wrapper(arguments)
    return unwrap_script_runner_exec(arguments) if name in SCRIPT_RUNNERS else None


def forwarded_script_args(runner: str, arguments: list[str], script: str) -> tuple[str, ...]:
    if FORWARDED_ARGS_MARKER in arguments:
        return tuple(arguments[arguments.index(FORWARDED_ARGS_MARKER) + 1 :])
    if runner in FORWARDING_RUNNERS and script in arguments:
        return tuple(arguments[arguments.index(script) + 1 :])
    return ()


def script_step(stripped: list[str], scripts: Mapping[str, str]) -> tuple[str, tuple[str, ...]] | None:
    if not stripped:
        return None
    runner = program_name(stripped[0])
    if runner not in SCRIPT_RUNNERS:
        return None
    script = invoked_script(runner, stripped[1:])
    if script is None or script not in scripts:
        return None
    return script, forwarded_script_args(runner, stripped[1:], script)


def inspect_segment(
    segment: list[str], scripts: Mapping[str, str], *, ci_enabled: bool, extra_args: tuple[str, ...]
) -> tuple[tuple[str, bool, tuple[str, ...]] | None, TestRunnerCall | None]:
    env, stripped = strip_env_prefix(segment)
    seg_ci = ci_enabled or env.get("CI") in CI_TRUTHY
    next_script = script_step(stripped, scripts)
    if next_script is not None:
        return (next_script[0], seg_ci, (*next_script[1], *extra_args)), None
    unwrapped = unwrap_test_runner(stripped)
    call = TestRunnerCall(unwrapped[0], (*unwrapped[1], *extra_args), seg_ci) if unwrapped is not None else None
    return None, call


def expand_command(
    command: str, scripts: Mapping[str, str], *, ci_enabled: bool, extra_args: tuple[str, ...]
) -> tuple[list[tuple[str, bool, tuple[str, ...]]], list[TestRunnerCall]]:
    queued_items: list[tuple[str, bool, tuple[str, ...]]] = []
    calls: list[TestRunnerCall] = []
    segments = command_segments(command)
    for index, segment in enumerate(segments):
        seg_extra = extra_args if index == len(segments) - 1 else ()
        queued, call = inspect_segment(segment, scripts, ci_enabled=ci_enabled, extra_args=seg_extra)
        if queued is not None:
            queued_items.append(queued)
        if call is not None:
            calls.append(call)
    return queued_items, calls


def test_runner_calls(commands: Iterable[str], scripts: Mapping[str, str]) -> list[TestRunnerCall]:
    calls: list[TestRunnerCall] = []
    visited: set[tuple[str, bool, tuple[str, ...]]] = set()
    pending: list[tuple[str, bool, tuple[str, ...]]] = [(command, False, ()) for command in commands]
    while pending:
        command, ci_enabled, extra_args = pending.pop(0)
        queued_items, found = expand_command(command, scripts, ci_enabled=ci_enabled, extra_args=extra_args)
        calls.extend(found)
        fresh = [item for item in queued_items if item not in visited]
        visited.update(fresh)
        pending.extend((scripts[item[0]], item[1], item[2]) for item in fresh)
    return calls


def _last_flag_state(args: tuple[str, ...], enable: frozenset[str], disable: frozenset[str]) -> bool | None:
    state: bool | None = None
    for arg in args:
        if arg in enable:
            state = True
        elif arg in disable:
            state = False
    return state


def hanging_reason(call: TestRunnerCall) -> str | None:
    if call.name == "vitest":
        if _last_flag_state(call.arguments, VITEST_WATCH_ENABLE, VITEST_WATCH_DISABLE) is True:
            return VITEST_HANG_MESSAGE
        args = list(call.arguments)
        safe = (
            call.ci_enabled
            or bool(VITEST_SAFE_SUBCOMMANDS & set(positionals(args)))
            or bool(VITEST_SAFE_FLAGS & set(args))
        )
        return None if safe else VITEST_HANG_MESSAGE
    has_watch = _last_flag_state(call.arguments, JEST_WATCH_FLAGS, JEST_WATCH_DISABLE_FLAGS) is True
    has_watch_all = _last_flag_state(call.arguments, JEST_WATCH_ALL_FLAGS, JEST_WATCH_ALL_DISABLE_FLAGS) is True
    return JEST_HANG_MESSAGE if has_watch or has_watch_all else None
