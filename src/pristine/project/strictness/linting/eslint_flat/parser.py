from dataclasses import dataclass, field
from typing import NoReturn

from pristine.project.repository.loading import Project
from pristine.project.strictness.linting.eslint_configurations import classify_flat_preset
from pristine.project.strictness.linting.eslint_flat.bindings import (
    CLOSE_BY_OPEN,
    find_export_statement,
    has_valid_tail,
    resolve_local_binding,
    scalar_literal,
    skip_balanced_end,
    skip_until_end,
)
from pristine.project.strictness.linting.eslint_flat.tokens import Token, extract_aliases, tokenize
from pristine.project.strictness.strictness import UnverifiedConfigError

DYNAMIC_FLAT_CONFIG = "uses dynamic flat configuration that pristine cannot statically verify"
MAX_NESTING_DEPTH = 64
KEY_KINDS = frozenset({"STR", "ID"})
CONFIG_WRAPPERS = frozenset({("defineConfig", ()), ("tseslint", ("config",)), ("js", ("defineConfig",))})
IGNORE_WRAPPERS = frozenset({("globalIgnores", ())})
MEMBER_DOT_SPAN = 2
PROP_STOPS = frozenset({("PUNCT", ","), ("PUNCT", "}")})
LIST_STOP = frozenset({("PUNCT", "]")})


@dataclass
class FlatParser:
    path: str
    tokens: list[Token]
    aliases: dict[str, str]
    index: int
    bound_end: int | None = None
    depth: int = 0
    extends: list[str] = field(default_factory=list)
    rules: dict[str, object] = field(default_factory=dict)

    def peek(self, offset: int = 0) -> Token | None:
        return self.tokens[pos] if (pos := self.index + offset) < len(self.tokens) else None

    def fail(self) -> NoReturn:
        raise UnverifiedConfigError(self.path, f"{self.path} {DYNAMIC_FLAT_CONFIG}")

    def consume(self, expected: Token) -> None:
        if self.peek() != expected:
            self.fail()
        self.index += 1

    def read_key(self) -> str:
        token = self.peek()
        if token is None or token[0] not in KEY_KINDS:
            self.fail()
        self.index += 1
        self.consume(("PUNCT", ":"))
        return token[1]

    def read_member_chain(self) -> list[str]:
        token = self.peek()
        if token is None or token[0] != "ID":
            self.fail()
        parts, self.index = [token[1]], self.index + 1
        while (current := self.peek()) is not None:
            nxt = self.peek(1)
            if current == ("PUNCT", ".") and nxt is not None and nxt[0] == "ID":
                parts.append(nxt[1])
                self.index += MEMBER_DOT_SPAN
            elif current == ("PUNCT", "[") and nxt is not None and nxt[0] == "STR":
                self.index += MEMBER_DOT_SPAN
                self.consume(("PUNCT", "]"))
                parts.append(nxt[1])
            else:
                break
        return parts

    def skip_balanced(self, open_char: str) -> None:
        end = skip_balanced_end(self.tokens, self.index, open_char)
        if end is None:
            self.fail()
        self.index = end

    def skip_until(self, stops: frozenset[Token]) -> None:
        end = skip_until_end(self.tokens, self.index, stops)
        if end is None:
            self.fail()
        self.index = end

    def classify_preset(self, parts: list[str], *, allow_rules_suffix: bool = False) -> None:
        role = self.aliases.get(parts[0])
        tail = tuple(parts[1:-1] if allow_rules_suffix and len(parts) > 1 and parts[-1] == "rules" else parts[1:])
        preset, known = classify_flat_preset(role, tail) if role is not None else (None, False)
        if not known:
            self.fail()
        if preset is not None:
            self.extends.append(preset)

    def enter_nested(self) -> None:
        self.depth += 1
        if self.depth > MAX_NESTING_DEPTH:
            self.fail()

    def parse_scalar(self) -> object:
        token = self.peek()
        if token is None:
            self.fail()
        self.index += 1
        valid, value = scalar_literal(token)
        if not valid:
            self.fail()
        return value

    def parse_rule_value(self) -> object:
        if self.peek() != ("PUNCT", "["):
            return self.parse_scalar()
        self.index += 1
        first = self.parse_scalar()
        self.skip_until(LIST_STOP)
        self.consume(("PUNCT", "]"))
        return [first]

    def parse_object(self, target_rules: dict[str, object] | None = None) -> None:
        self.enter_nested()
        self.consume(("PUNCT", "{"))
        has_files, local_rules = False, ({} if target_rules is None else target_rules)
        while (token := self.peek()) is not None and token != ("PUNCT", "}"):
            if target_rules is not None and token == ("SPREAD", "..."):
                self.index += 1
                self.classify_preset(self.read_member_chain(), allow_rules_suffix=True)
            else:
                has_files = self.parse_property(self.read_key(), target_rules, local_rules) or has_files
            self.index += 1 if self.peek() == ("PUNCT", ",") else 0
        self.consume(("PUNCT", "}"))
        self.depth -= 1
        if target_rules is None and not has_files:
            self.rules.update(local_rules)

    def parse_property(self, key: str, target_rules: dict[str, object] | None, local_rules: dict[str, object]) -> bool:
        if target_rules is not None:
            target_rules[key] = self.parse_rule_value()
        elif key == "extends":
            self.parse_item()
        elif key == "rules":
            self.parse_object(local_rules)
        else:
            self.skip_until(PROP_STOPS)
            return key == "files"
        return False

    def parse_sequence(self, open_char: str) -> None:
        self.enter_nested()
        close_char = CLOSE_BY_OPEN[open_char]
        self.consume(("PUNCT", open_char))
        while (token := self.peek()) is not None and token != ("PUNCT", close_char):
            self.parse_item()
            self.index += 1 if self.peek() == ("PUNCT", ",") else 0
        self.consume(("PUNCT", close_char))
        self.depth -= 1

    def parse_wrapper_call(self, parts: list[str]) -> None:
        key = (self.aliases.get(parts[0]), tuple(parts[1:]))
        if key in IGNORE_WRAPPERS:
            self.skip_balanced("(")
        elif key in CONFIG_WRAPPERS:
            self.parse_sequence("(")
        else:
            self.fail()

    def parse_item(self) -> None:
        token = self.peek()
        if token == ("SPREAD", "..."):
            self.index += 1
            parts = self.read_member_chain()
            self.fail() if self.peek() == ("PUNCT", "(") else self.classify_preset(parts)
            return
        if token in {("PUNCT", "["), ("PUNCT", "{")}:
            self.parse_sequence("[") if token[1] == "[" else self.parse_object()
            return
        parts = self.read_member_chain()
        self.parse_wrapper_call(parts) if self.peek() == ("PUNCT", "(") else self.classify_preset(parts)

    def parse_root(self) -> dict[str, object]:
        if self.peek() == ("PUNCT", "["):
            self.parse_sequence("[")
        else:
            parts = self.read_member_chain()
            self.parse_wrapper_call(parts) if self.peek() == ("PUNCT", "(") else self.fail()
        if not has_valid_tail(self.tokens, self.index, self.bound_end):
            self.fail()
        return {"extends": self.extends, "rules": self.rules}


def parse_flat_config(project: Project, path: str) -> dict[str, object]:
    text = project.reader.text(path)
    if text is None:
        raise UnverifiedConfigError(path, f"{path} is unreadable")
    tokens = tokenize(text)
    if (exported := find_export_statement(tokens)) is None:
        raise UnverifiedConfigError(path, f"{path} {DYNAMIC_FLAT_CONFIG}")
    start, bound_end = resolve_local_binding(tokens, *exported)
    return FlatParser(path, tokens, extract_aliases(tokens, exported[1]), start, bound_end).parse_root()
