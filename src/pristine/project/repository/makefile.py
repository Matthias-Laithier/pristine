import re
from collections import deque
from dataclasses import dataclass
from typing import Protocol

from pristine.project.commands.shell import invoked_make_targets
from pristine.project.repository.makefile_syntax import Rule, parse_makefile

DEFAULT_VARIABLES = {"MAKE": "make"}
VARIABLE_REFERENCE = re.compile(r"\$[({]([\w.\-]+)[)}]")
EXPANSION_DEPTH_LIMIT = 10
FAST_GATE = "check"
COMPLETE_GATE = "check-all"
INCLUDE_PATTERN_MARKERS = ("$", "*", "?", "[")


class Reader(Protocol):
    checked: set[str]

    def text(self, relative: str) -> str | None:
        pass

    def is_local_file(self, relative: str) -> bool:
        pass


@dataclass(frozen=True)
class Makefile:
    path: str
    rules: dict[str, Rule]
    variables: dict[str, str]
    special_targets: frozenset[str] = frozenset()

    def expand(self, text: str) -> str:
        if "$" not in text:
            return text
        for _ in range(EXPANSION_DEPTH_LIMIT):
            expanded = VARIABLE_REFERENCE.sub(lambda match: self.variables.get(match[1], match[0]), text)
            if expanded == text:
                return expanded
            text = expanded
        return text


@dataclass(frozen=True)
class Reach:
    targets: frozenset[str]
    commands: tuple[str, ...]


def reach(makefile: Makefile, target: str) -> Reach:
    reached: set[str] = set()
    commands: list[str] = []
    pending = [target]
    while pending:
        name = pending.pop()
        if name in reached or name not in makefile.rules:
            continue
        reached.add(name)
        rule = makefile.rules[name]
        recipe = [makefile.expand(line) for line in rule.recipe]
        commands.extend(recipe)
        pending.extend(makefile.expand(" ".join(rule.prerequisites)).split())
        pending.extend(invoked for command in recipe for invoked in invoked_make_targets(command))
    return Reach(frozenset(reached), tuple(commands))


def _merged_rule(existing: Rule | None, addition: Rule) -> Rule:
    if existing is None:
        return addition
    return Rule(
        existing.path,
        existing.line,
        [*existing.prerequisites, *addition.prerequisites],
        [*existing.recipe, *addition.recipe],
        [*existing.ignored_error_commands, *addition.ignored_error_commands],
    )


def _followable_include(reader: Reader, name: str) -> bool:
    return not any(marker in name for marker in INCLUDE_PATTERN_MARKERS) and reader.is_local_file(name)


def load_makefile(reader: Reader, path: str) -> Makefile | None:
    rules: dict[str, Rule] = {}
    variables = dict(DEFAULT_VARIABLES)
    pending, visited, special_targets = deque([path]), set(), set()
    while pending:
        current = pending.popleft()
        text = None if current in visited else reader.text(current)
        visited.add(current)
        if text is None:
            continue
        syntax = parse_makefile(text, current)
        rules |= {name: _merged_rule(rules.get(name), addition) for name, addition in syntax.rules.items()}
        variables.update(syntax.variables)
        special_targets.update(syntax.special_targets)
        pending.extend(name for name in syntax.includes if _followable_include(reader, name))
    return Makefile(path, rules, variables, frozenset(special_targets)) if path in reader.checked else None
