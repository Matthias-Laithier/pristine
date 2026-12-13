import re
import shlex
from collections.abc import Iterable, Iterator, Mapping, Sequence
from functools import lru_cache

from pristine.project.commands.wrappers import WRAPPERS, wrapper_child

OPERATOR_CHARACTERS = frozenset("();&|")
MAKE_PROGRAMS = frozenset({"make", "gmake"})
MAKE_REDIRECTING_OPTIONS = ("-C", "--directory", "-f", "--file", "--makefile")
GUARD_PREFIX_ARGUMENTS = ("test", "-z")
GUARD_WORD_COUNT = 3
GUARDED_COMMAND = re.compile(r"^\"?\$\$\((.+)\)\"?$")
SCRIPT_RUNNERS = frozenset({"npm", "pnpm", "yarn", "bun"})
RUN_COMMANDS = frozenset({"run", "run-script"})
DIRECT_SCRIPT_RUNNERS = frozenset({"pnpm", "yarn"})
NPM_SCRIPT_ALIASES = {"test": "test", "t": "test", "start": "start"}
OTHER_PACKAGE_OPTIONS = ("--prefix", "-C", "--dir", "--cwd", "--filter", "-F", "-w", "--workspace", "-r", "--recursive")
MAKE_PREFIX_CHARS = frozenset("@+-")
SWALLOW_FALLBACKS = frozenset({"true", ":"})


@lru_cache(maxsize=512)
def words_of(command: str) -> tuple[str, ...]:
    lexer = shlex.shlex(command, posix=True, punctuation_chars=True)
    lexer.whitespace_split = True
    try:
        return tuple(lexer)
    except ValueError:
        return tuple(command.split())


def is_operator(word: str) -> bool:
    return bool(word) and word[0] in OPERATOR_CHARACTERS and all(ch in OPERATOR_CHARACTERS for ch in word)


@lru_cache(maxsize=512)
def command_segments(command: str) -> tuple[tuple[str, ...], ...]:
    segments: list[list[str]] = [[]]
    for word in words_of(command):
        if is_operator(word):
            segments.append([])
        else:
            segments[-1].append(word)
    return tuple(tuple(segment) for segment in segments if segment)


def program_name(word: str) -> str:
    return word.rsplit("/", 1)[-1]


def call_words(words: tuple[str, ...]) -> list[tuple[str, tuple[str, ...]]]:
    name, arguments = program_name(words[0]), words[1:]
    calls = [(name, arguments)]
    if name in WRAPPERS and (child := wrapper_child(name, arguments)) is not None:
        calls.append((program_name(child[0]), child[1:]))
    return calls


def _strip_make_prefix(command: str) -> tuple[str, bool]:
    stripped = command.lstrip()
    idx = 0
    while idx < len(stripped) and stripped[idx] in MAKE_PREFIX_CHARS:
        idx += 1
    return stripped[idx:], "-" in stripped[:idx]


def _is_swallow_fallback(segment: Sequence[str]) -> bool:
    if not segment:
        return False
    head = program_name(segment[0])
    if head in SWALLOW_FALLBACKS:
        return True
    return head == "exit" and (len(segment) == 1 or segment[1] == "0")


def _segment_after(words: Sequence[str], start: int) -> list[str]:
    rest: list[str] = []
    for nxt in words[start:]:
        if is_operator(nxt):
            break
        rest.append(nxt)
    return rest


def command_swallows_failure(command: str) -> bool:
    cleaned, ignores_exit = _strip_make_prefix(command)
    if ignores_exit:
        return True
    words = words_of(cleaned)
    return any(_is_swallow_fallback(_segment_after(words, idx + 1)) for idx, word in enumerate(words) if word == "||")


def _unescaped_segments(command: str) -> tuple[tuple[str, ...], ...]:
    cleaned, ignores_exit = _strip_make_prefix(command)
    if ignores_exit:
        return ()
    words = words_of(cleaned)
    segments: list[tuple[list[str], str]] = [([], "")]
    for word in words:
        if is_operator(word):
            segments[-1] = (segments[-1][0], word)
            segments.append(([], ""))
        else:
            segments[-1][0].append(word)
    kept: list[tuple[str, ...]] = []
    for idx, (seg, op) in enumerate(segments):
        if not seg:
            continue
        nxt = segments[idx + 1][0] if idx + 1 < len(segments) else []
        if op == "||" and _is_swallow_fallback(nxt):
            continue
        kept.append(tuple(seg))
    return tuple(kept)


@lru_cache(maxsize=512)
def _command_calls(command: str) -> tuple[tuple[str, tuple[str, ...]], ...]:
    return tuple(call for words in _unescaped_segments(command) for call in call_words(words))


def program_calls(command: str, programs: frozenset[str]) -> Iterator[tuple[str, list[str]]]:
    for name, arguments in _command_calls(command):
        if name in programs:
            yield name, list(arguments)


def guarded_program_calls(command: str, programs: frozenset[str]) -> Iterator[tuple[str, list[str]]]:
    if "$$(" not in command:
        return
    words = words_of(command)
    if len(words) != GUARD_WORD_COUNT or words[:2] != GUARD_PREFIX_ARGUMENTS:
        return
    if guard := GUARDED_COMMAND.match(words[2]):
        yield from program_calls(guard[1], programs)


def positionals(arguments: Sequence[str]) -> list[str]:
    return [argument for argument in arguments if not argument.startswith("-")]


def invoked_make_targets(command: str) -> list[str]:
    return [
        argument
        for _, arguments in program_calls(command, MAKE_PROGRAMS)
        if not any(option.startswith(MAKE_REDIRECTING_OPTIONS) for option in arguments)
        for argument in positionals(arguments)
        if "=" not in argument
    ]


def invoked_script(runner: str, arguments: Sequence[str]) -> str | None:
    words = positionals(arguments)
    if not words or any(argument.startswith(OTHER_PACKAGE_OPTIONS) for argument in arguments):
        return None
    if words[0] in RUN_COMMANDS:
        return words[1] if len(words) > 1 else None
    if runner in DIRECT_SCRIPT_RUNNERS:
        return words[0]
    return NPM_SCRIPT_ALIASES.get(words[0]) if runner == "npm" else None


def with_package_scripts(commands: Iterable[str], scripts: Mapping[str, str]) -> list[str]:
    expanded = list(commands)
    if not scripts:
        return expanded
    visited: set[str] = set()
    pending = list(expanded)
    while pending:
        names = {
            name
            for runner, arguments in program_calls(pending.pop(), SCRIPT_RUNNERS)
            if (name := invoked_script(runner, arguments)) is not None and name in scripts and name not in visited
        }
        visited.update(names)
        pending.extend(scripts[name] for name in sorted(names))
    return [*expanded, *(scripts[name] for name in sorted(visited))]
