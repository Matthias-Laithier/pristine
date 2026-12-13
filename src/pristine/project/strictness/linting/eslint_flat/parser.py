from collections.abc import Callable
from dataclasses import dataclass, field
from typing import NoReturn

from pristine.project.repository.loading import Project
from pristine.project.strictness.linting.eslint_configurations import classify_flat_preset
from pristine.project.strictness.linting.eslint_flat import bindings
from pristine.project.strictness.linting.eslint_flat.tokens import Token, extract_aliases, tokenize
from pristine.project.strictness.strictness import UnverifiedConfigError

DYNAMIC_FLAT_CONFIG = "uses dynamic flat configuration that pristine cannot statically verify"
MAX_NESTING_DEPTH = 64
KEY_KINDS = frozenset({"STR", "ID"})
CONFIG_WRAPPERS = frozenset({("defineConfig", ()), ("tseslint", ("config",)), ("js", ("defineConfig",))})
IGNORE_WRAPPERS = frozenset({("globalIgnores", ())})
DIRECTIVE_OPTION = "reportUnusedDisableDirectives"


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
    linter_options: dict[str, object] = field(default_factory=dict)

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
        self.consume(bindings.COLON)
        return token[1]

    def read_member_chain(self) -> list[str]:
        chain = bindings.read_member_chain(self.tokens, self.index)
        if chain is None:
            self.fail()
        parts, self.index = chain
        return parts

    def skip_until(self, stops: frozenset[Token]) -> None:
        if (end := bindings.skip_until_end(self.tokens, self.index, stops)) is None:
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
        valid, value = bindings.scalar_literal(token)
        return value if valid else self.fail()

    def parse_rule_value(self) -> object:
        if self.peek() != bindings.LBRACK:
            return self.parse_scalar()
        self.index += 1
        first = self.parse_scalar()
        self.skip_until(bindings.LIST_STOP)
        self.consume(bindings.RBRACK)
        return [first]

    def parse_linter_options(self, target: dict[str, object]) -> None:
        self.enter_nested()
        self.consume(bindings.LBRACE)
        while (token := self.peek()) is not None and token != bindings.RBRACE:
            key = self.read_key()
            if key == DIRECTIVE_OPTION:
                target[key] = self.parse_scalar()
            else:
                self.skip_until(bindings.PROP_STOPS)
            self.index += int(self.peek() == bindings.COMMA)
        self.consume(bindings.RBRACE)
        self.depth -= 1

    def parse_object(self, target_rules: dict[str, object] | None = None) -> None:
        self.enter_nested()
        self.consume(bindings.LBRACE)
        has_files, has_extends, local_options = False, False, {}
        local_rules = {} if target_rules is None else target_rules
        while (token := self.peek()) is not None and token != bindings.RBRACE:
            if target_rules is not None and token == bindings.SPREAD:
                self.index += 1
                self.classify_preset(self.read_member_chain(), allow_rules_suffix=True)
            else:
                key = self.read_key()
                has_extends = has_extends or (target_rules is None and key == "extends")
                has_files = self.parse_property(key, target_rules, local_rules, local_options) or has_files
            self.index += int(self.peek() == bindings.COMMA)
        self.consume(bindings.RBRACE)
        self.depth -= 1
        if target_rules is None and (not has_files or has_extends):
            self.rules.update(local_rules)
            self.linter_options.update(local_options)

    def parse_property(
        self, key: str, target_rules: dict[str, object] | None, rules: dict[str, object], options: dict[str, object]
    ) -> bool:
        if target_rules is not None:
            target_rules[key] = self.parse_rule_value()
            return False
        handlers: dict[str, Callable[[], None]] = {
            "extends": self.parse_item,
            "rules": lambda: self.parse_object(rules),
            "linterOptions": lambda: self.parse_linter_options(options),
        }
        handler = handlers.get(key)
        if handler is not None:
            handler()
            return False
        start = self.index
        self.skip_until(bindings.PROP_STOPS)
        return key == "files" and bindings.is_narrow_files_filter(self.tokens, start, self.index)

    def parse_sequence(self, open_char: str) -> None:
        self.enter_nested()
        close_tok = ("PUNCT", bindings.CLOSE_BY_OPEN[open_char])
        self.consume(("PUNCT", open_char))
        while (token := self.peek()) is not None and token != close_tok:
            self.parse_item()
            self.index += int(self.peek() == bindings.COMMA)
        self.consume(close_tok)
        self.depth -= 1

    def parse_wrapper_call(self, parts: list[str]) -> None:
        key = (self.aliases.get(parts[0]), tuple(parts[1:]))
        if key in IGNORE_WRAPPERS:
            if (end := bindings.skip_balanced_end(self.tokens, self.index, "(")) is None:
                self.fail()
            self.index = end
        elif key in CONFIG_WRAPPERS:
            self.parse_sequence("(")
        else:
            self.fail()

    def parse_item(self) -> None:
        token = self.peek()
        if token == bindings.SPREAD:
            self.index += 1
            parts = self.read_member_chain()
            self.fail() if self.peek() == bindings.LPAREN else self.classify_preset(parts)
            return
        if token in bindings.CONTAINER_OPENS:
            self.parse_sequence("[") if token == bindings.LBRACK else self.parse_object()
            return
        parts = self.read_member_chain()
        self.parse_wrapper_call(parts) if self.peek() == bindings.LPAREN else self.classify_preset(parts)

    def parse_root(self) -> dict[str, object]:
        if self.peek() == bindings.LBRACK:
            self.parse_sequence("[")
        else:
            parts = self.read_member_chain()
            self.parse_wrapper_call(parts) if self.peek() == bindings.LPAREN else self.fail()
        if not bindings.has_valid_tail(self.tokens, self.index, self.bound_end):
            self.fail()
        return {"extends": self.extends, "rules": self.rules, "linterOptions": self.linter_options}


def parse_flat_config(project: Project, path: str) -> dict[str, object]:
    text = project.reader.text(path)
    if text is None:
        raise UnverifiedConfigError(path, f"{path} is unreadable")
    tokens = tokenize(text)
    if (exported := bindings.find_export_statement(tokens)) is None:
        raise UnverifiedConfigError(path, f"{path} {DYNAMIC_FLAT_CONFIG}")
    start, bound_end = bindings.resolve_local_binding(tokens, *exported)
    return FlatParser(path, tokens, extract_aliases(tokens, exported[1]), start, bound_end).parse_root()
