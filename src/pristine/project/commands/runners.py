import re
from collections import deque
from collections.abc import Iterable, Mapping
from dataclasses import dataclass

from pristine.project.commands.shell import SCRIPT_RUNNERS, command_segments, invoked_script, program_name
from pristine.project.commands.wrappers import WRAPPERS, wrapper_child

ENV_ASSIGNMENT = re.compile(r"^([A-Za-z_][A-Za-z0-9_]*)=(.*)$")
ENV_WRAPPERS = frozenset({"env", "cross-env"})
CI_TRUTHY = frozenset({"true", "1"})
TEST_RUNNERS = frozenset({"vitest", "jest"})
EXEC_WRAPPERS = frozenset({"pnpx", "bunx"})
EXEC_PACKAGE_OPTIONS = frozenset({"-p", "--package"})
RUNNER_EXEC_SUBCOMMANDS = frozenset({"exec", "dlx", "x"})
FORWARDING_RUNNERS = frozenset({"pnpm", "yarn", "bun"})
VITEST_SAFE = frozenset({"--run", "--run=true", "--watch=false", "--no-watch", "--version", "-v", "--help", "-h"}) | {
    "run",
    "list",
}
VITEST_WATCH_ENABLE = frozenset({"--watch", "--watch=true", "--run=false"})
WATCH_DISABLE = frozenset({"--watch=false", "--no-watch"})
JEST_WATCH_FLAGS = frozenset({"--watch", "--watch=true"})
JEST_WATCH_ALL_FLAGS = frozenset({"--watchAll", "--watchAll=true"})
JEST_WATCH_ALL_DISABLE = frozenset({"--watchAll=false", "--no-watchAll"})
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


def _strip_env_prefix(words: tuple[str, ...]) -> tuple[bool, tuple[str, ...]]:
    prefix_ci = False
    index = 0
    while index < len(words):
        word = words[index]
        if program_name(word) in ENV_WRAPPERS:
            index += 1
        elif "=" in word and (match := ENV_ASSIGNMENT.match(word)):
            prefix_ci = match[2] in CI_TRUTHY if match[1] == "CI" else prefix_ci
            index += 1
        else:
            break
    return prefix_ci, words[index:]


def _unwrap_exec(arguments: tuple[str, ...]) -> tuple[str, tuple[str, ...]] | None:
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


def _unwrap_script_runner_exec(arguments: tuple[str, ...]) -> tuple[str, tuple[str, ...]] | None:
    index = 0
    while index < len(arguments) and arguments[index].startswith("-") and arguments[index] != "--":
        index += 1
    if index < len(arguments) and arguments[index] in RUNNER_EXEC_SUBCOMMANDS:
        index += 1
    if index < len(arguments) and arguments[index] == "--":
        index += 1
    if index >= len(arguments):
        return None
    child = program_name(arguments[index])
    return (child, arguments[index + 1 :]) if child in TEST_RUNNERS else None


def _unwrap_test_runner(words: tuple[str, ...]) -> tuple[str, tuple[str, ...]] | None:
    if not words:
        return None
    name, arguments = program_name(words[0]), words[1:]
    if name in TEST_RUNNERS:
        return name, arguments
    if name in WRAPPERS:
        child = wrapper_child(name, arguments)
        if child is not None and len(child) > 0 and (target := program_name(child[0])) in TEST_RUNNERS:
            return target, child[1:]
        return None
    if name in EXEC_WRAPPERS:
        return _unwrap_exec(arguments)
    return _unwrap_script_runner_exec(arguments) if name in SCRIPT_RUNNERS else None


def _forwarded_script_args(runner: str, arguments: tuple[str, ...], script: str) -> tuple[str, ...]:
    try:
        return arguments[arguments.index("--") + 1 :]
    except ValueError:
        pass
    if runner in FORWARDING_RUNNERS:
        try:
            return arguments[arguments.index(script) + 1 :]
        except ValueError:
            pass
    return ()


def _script_step(stripped: tuple[str, ...], scripts: Mapping[str, str]) -> tuple[str, tuple[str, ...]] | None:
    if not stripped or not scripts:
        return None
    runner = program_name(stripped[0])
    if runner not in SCRIPT_RUNNERS:
        return None
    args = stripped[1:]
    script = invoked_script(runner, args)
    if script is None or script not in scripts:
        return None
    return script, _forwarded_script_args(runner, args, script)


def _expand_command(
    command: str,
    scripts: Mapping[str, str],
    *,
    ci_enabled: bool,
    extra_args: tuple[str, ...],
    calls: list[TestRunnerCall],
) -> list[tuple[str, bool, tuple[str, ...]]]:
    queued: list[tuple[str, bool, tuple[str, ...]]] = []
    segments = command_segments(command)
    last = len(segments) - 1
    for index, segment in enumerate(segments):
        prefix_ci, stripped = _strip_env_prefix(segment)
        seg_ci = ci_enabled or prefix_ci
        seg_extra = extra_args if index == last else ()
        if (step := _script_step(stripped, scripts)) is not None:
            queued.append((step[0], seg_ci, (*step[1], *seg_extra)))
        elif (unwrapped := _unwrap_test_runner(stripped)) is not None:
            calls.append(TestRunnerCall(unwrapped[0], (*unwrapped[1], *seg_extra), seg_ci))
    return queued


def test_runner_calls(commands: Iterable[str], scripts: Mapping[str, str]) -> list[TestRunnerCall]:
    initial = tuple(commands)
    if not any("vitest" in text or "jest" in text for text in (*initial, *scripts.values())):
        return []
    calls: list[TestRunnerCall] = []
    visited: set[tuple[str, bool, tuple[str, ...]]] = set()
    pending: deque[tuple[str, bool, tuple[str, ...]]] = deque((command, False, ()) for command in initial)
    while pending:
        command, ci_enabled, extra_args = pending.popleft()
        fresh = [
            item
            for item in _expand_command(command, scripts, ci_enabled=ci_enabled, extra_args=extra_args, calls=calls)
            if item not in visited
        ]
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
        if _last_flag_state(call.arguments, VITEST_WATCH_ENABLE, WATCH_DISABLE) is True:
            return VITEST_HANG_MESSAGE
        safe = call.ci_enabled or not VITEST_SAFE.isdisjoint(call.arguments)
        return None if safe else VITEST_HANG_MESSAGE
    has_watch = _last_flag_state(call.arguments, JEST_WATCH_FLAGS, WATCH_DISABLE) is True
    has_watch_all = _last_flag_state(call.arguments, JEST_WATCH_ALL_FLAGS, JEST_WATCH_ALL_DISABLE) is True
    return JEST_HANG_MESSAGE if has_watch or has_watch_all else None
