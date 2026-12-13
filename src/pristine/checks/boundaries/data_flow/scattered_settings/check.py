import re
from collections.abc import Iterator
from itertools import chain

lazy from tree_sitter import Node

from pristine.checks.boundaries.data_flow.scattered_settings.composition_roots import is_composition_root, is_within
from pristine.checks.definitions import FileCheck
from pristine.checks.prefilters import mentions_any, requiring
from pristine.clients.literals import string_content
from pristine.clients.script_calls import enclosing_function, script_scopes
from pristine.reports.findings import Finding, Severity
from pristine.services.grammars import SCRIPT_LANGUAGES
from pristine.syntax.calls import callee_of
from pristine.syntax.parsing import ParsedFile, function_name, line_of, module_statements, node_text
from pristine.syntax.python_calls import import_bindings, qualified_callee
from pristine.syntax.python_strings import is_constant_string

CHECK_ID = "SAFE-1"
MENTIONS_ENVIRONMENT = mentions_any(
    {"python": ("environ", "getenv"), **dict.fromkeys(SCRIPT_LANGUAGES, ("process.env",))}
)
MESSAGE = "environment read inside a function; validate settings once at startup and pass the typed settings value in"
SETTINGS_BASES = ("pydantic_settings", "pydantic.BaseSettings", "pydantic.v1.BaseSettings")
ENVIRONMENT_CALLS = frozenset({"os.environ.get", "os.getenv"})
WRITE_TARGETS = {"assignment": "left", "augmented_assignment": "left"}
SCRIPT_ASSIGN_KINDS = frozenset({"assignment_expression", "augmented_assignment_expression"})
PUBLIC_PREFIXES = ("NEXT_PUBLIC_", "REACT_APP_", "VITE_", "PUBLIC_")
STARTUP_NAMES = frozenset(["main", "bootstrap", "startup", "configure", "loadSettings", "loadConfig", "getConfig"])
STARTUP_FILES = frozenset(
    ["main", "cli", "config", "settings", "next.config", "vite.config", "nuxt.config", "svelte.config"]
)
VARIABLE_NAME = re.compile(r"[A-Za-z_][A-Za-z0-9_]*")
PROCESS_VARIABLES = re.compile(
    r"PATH|HOME|USER(NAME|PROFILE)?|SHELL|TERM|EDITOR|VISUAL|PAGER|TE?MP(DIR)?|PWD|LANG|LC_\w+|XDG_\w+|DISPLAY"
    r"|COLUMNS|LINES|NO_COLOR|FORCE_COLOR|CI|VIRTUAL_ENV|PYTHON\w*|SSH_\w+|(LOCAL)?APPDATA|SYSTEMROOT|COMSPEC"
    r"|HOSTNAME|KUBERNETES_\w+|PROGRAMFILES(\(X86\)|W6432)?|WINDIR|SSL_CERT_(FILE|DIR)|(HTTPS?|NO|ALL)_PROXY"
    r"|BUILDKITE(_\w+)?|GITHUB_(ACTIONS|REF|REF_NAME|SHA|RUN_\w+|WORKSPACE|EVENT_\w+|OUTPUT|STEP_SUMMARY)"
)


def is_app_setting(name: str) -> bool:
    return VARIABLE_NAME.fullmatch(name) is not None and PROCESS_VARIABLES.fullmatch(name) is None


def defines_settings_class(parsed: ParsedFile, bindings: dict[str, str]) -> bool:
    classes: dict[str, list[str]] = {}
    for node in parsed.nodes_of("class_definition"):
        bases = node.child_by_field_name("superclasses")
        classes[parsed.text_of(node.child_by_field_name("name")) or ""] = (
            [] if bases is None else [parsed.text_of(b) or "" for b in bases.named_children]
        )
    settings = {
        name
        for name, bases in classes.items()
        if any(is_within(qualified_callee(base, bindings), SETTINGS_BASES) for base in bases)
    }
    pending = classes.keys() - settings
    while subclasses := {name for name in pending if not settings.isdisjoint(classes[name])}:
        settings |= subclasses
        pending -= subclasses
    return bool(settings)


def read_key(node: Node, bindings: dict[str, str]) -> Node | None:
    if node.type == "call":
        args = (
            node.child_by_field_name("arguments")
            if qualified_callee(callee_of(node), bindings) in ENVIRONMENT_CALLS
            else None
        )
        return args.named_child(0) if args is not None and args.named_child_count else None
    subject = node_text(node.child_by_field_name("value")) or ""
    if qualified_callee(subject, bindings) != "os.environ":
        return None
    parent = node.parent
    is_written = parent is not None and (
        parent.child_by_field_name(WRITE_TARGETS.get(parent.type, "")) == node or parent.type == "delete_statement"
    )
    return None if is_written else node.child_by_field_name("subscript")


def python_environment_reads(parsed: ParsedFile, bindings: dict[str, str]) -> Iterator[Node]:
    constants = {
        name: value
        for stmt in module_statements(parsed.root)
        if stmt.type == "assignment"
        and (name := parsed.text_of(stmt.child_by_field_name("left"))) is not None
        and (value := stmt.child_by_field_name("right")) is not None
        and is_constant_string(value)
    }
    for node in parsed.nodes_of("call", "subscript"):
        key = read_key(node, bindings)
        literal = constants.get(parsed.text_of(key) or "") if key is not None and key.type == "identifier" else key
        if (
            literal is None
            or not is_constant_string(literal)
            or not is_app_setting((parsed.text_of(literal) or "").strip("'\""))
        ):
            continue
        scope = enclosing_function(node)
        if scope is not None and not function_name(scope).startswith("pytest_"):
            yield node


def python_read_lines(parsed: ParsedFile) -> list[int]:
    if parsed.is_test:
        return []
    bindings = import_bindings(parsed)
    if not any(value == "os" or value.startswith("os.") for value in bindings.values()):
        return []
    lines = sorted({line_of(node) for node in python_environment_reads(parsed, bindings)})
    if not lines or defines_settings_class(parsed, bindings) or is_composition_root(parsed, bindings):
        return []
    return lines


def script_environment_key(node: Node) -> str | None:
    if node_text(node.child_by_field_name("object")) != "process.env":
        return None
    key = node.child_by_field_name("property") or node.child_by_field_name("index")
    name = node_text(key) if node.type == "member_expression" else string_content(key)
    parent = node.parent
    is_write = parent is not None and (
        (parent.type in SCRIPT_ASSIGN_KINDS and parent.child_by_field_name("left") == node)
        or parent.type == "update_expression"
        or (parent.type == "unary_expression" and node_text(parent.child_by_field_name("operator")) == "delete")
    )
    return None if is_write else name


def script_read_lines(parsed: ParsedFile) -> list[int]:
    if parsed.is_test or parsed.pure_path.stem in STARTUP_FILES or parsed.text.startswith("#!"):
        return []
    scopes = script_scopes(parsed)
    lines: set[int] = set()
    for node in chain(parsed.nodes_of("member_expression"), parsed.nodes_of("subscript_expression")):
        key = script_environment_key(node)
        if (
            key is None
            or not is_app_setting(key)
            or key.startswith(PUBLIC_PREFIXES)
            or key in {"NODE_ENV", "NODE_OPTIONS"}
        ):
            continue
        function = enclosing_function(node)
        if (
            function is not None
            and function_name(function) not in STARTUP_NAMES
            and not scopes.is_shadowed(node, "process")
        ):
            lines.add(line_of(node))
    return sorted(lines)


def check_scattered_settings(parsed: ParsedFile) -> list[Finding]:
    if parsed.language in SCRIPT_LANGUAGES:
        lines = script_read_lines(parsed)
    elif parsed.language == "python":
        lines = python_read_lines(parsed)
    else:
        return []
    return [Finding(parsed.path, line, CHECK_ID, Severity.WARNING, MESSAGE) for line in lines]


CHECK = FileCheck(
    check_id=CHECK_ID,
    title="Scattered Settings Reads",
    summary=(
        "Python reads of a named setting (os.environ[...], os.environ.get, os.getenv) inside functions, keyed by "
        "a string literal or a same-module string constant. Modules defining a pydantic-settings BaseSettings "
        "subclass, tests, pytest hooks, process variables such as PATH or HOME, and composition roots are exempt: "
        "modules with a __main__ guard or a shebang, __main__.py and the modules it imports, the modules that "
        "pyproject.toml scripts name, and modules defining invoke or nox tasks."
        " JS/TS literal process.env property/index reads in functions; tests, shebangs, named startup/config "
        "modules and functions, process variables, NODE_ENV/NODE_OPTIONS and framework public-env prefixes are exempt."
    ),
    run=requiring(lambda p: not p.is_test and MENTIONS_ENVIRONMENT(p), check_scattered_settings),
)
