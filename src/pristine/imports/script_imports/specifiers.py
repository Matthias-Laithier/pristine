import re
from collections.abc import Iterator

TEMPLATE_INTERPOLATION = "${"
RELATIVE_SPECIFIER = re.compile(r"\.\.?(/|$)")
MEMBER_ACCESS_CHARACTERS = frozenset("_$.")
MAX_NAMED_IMPORT_LINES = 20
_NAMED_IMPORT = re.compile(r"^\s*(?:import|export)\s+(?:type\s+)?\{([^}]+)\}\s+from\s+['\"`]", re.DOTALL)
_NAMED_SPEC = re.compile(r"^(?:type\s+)?([A-Za-z_$][\w$]*)")
_SPECIFIER_GROUPS = frozenset({"clause", "eclause", "bare", "call", "rcall", "url"})
SPECIFIER = r"(?P<{name}_quote>['\"`])(?P<{name}>[^'\"`\n]+)(?P={name}_quote)"
_IDENT = r"(?!import\b|export\b|require\b)[\w$]+"
_STAR_CLAUSE = r"\*(?:\s+as\s+" + _IDENT + r")?"
_NAMED_CLAUSE = r"\{\s*(?:" + _IDENT + r"(?:(?:\s*,\s*|\s+)" + _IDENT + r")*\s*,?\s*)?\}"
_BINDING_CLAUSE = rf"(?:{_STAR_CLAUSE}|{_NAMED_CLAUSE}|{_IDENT}(?:\s*,\s*(?:{_STAR_CLAUSE}|{_NAMED_CLAUSE}))?)"
TOP_LEVEL_TYPE_IMPORT = re.compile(r"^(?:import|export)\s+type\s+(?!from\b)[\w$*{]")
NAMED_ONLY_IMPORT = re.compile(r"^(?:import|export)\s*\{\s*(?P<body>[^}]*)\}\s*from\b")
TYPE_NAMED_SPECIFIER = re.compile(r"type\s+(?:(?!as\b)[\w$]+|[\w$]+\s+as\s+[\w$]+)")

_STRINGS = (
    r"'[^'\\\n]*(?:\\.[^'\\\n]*)*'",
    r"\"[^\"\\\n]*(?:\\.[^\"\\\n]*)*\"",
    r"`[^`\\]*(?:\\.[^`\\]*)*`",
)
_COMMENT = r"/(?:/[^\n]*|\*[^*]*(?:\*(?!/)[^*]*)*\*/)"
_IMPORT_ALL = (
    r"import(?:"
    + r"\s+(?:type\s+)?"
    + _BINDING_CLAUSE
    + r"\s*\bfrom\s*"
    + SPECIFIER.format(name="clause")
    + r"|\s*"
    + SPECIFIER.format(name="bare")
    + r"|\s*\(\s*"
    + SPECIFIER.format(name="call")
    + r"\s*[,)])"
)
_EXPORT_CLAUSE = r"export\s+(?:type\s+)?" + _BINDING_CLAUSE + r"\s*\bfrom\s*" + SPECIFIER.format(name="eclause")
_REQUIRE_CALL = r"require\s*\(\s*" + SPECIFIER.format(name="rcall") + r"\s*[,)]"
_URL_CALL = r"new\s+URL\s*\(\s*" + SPECIFIER.format(name="url") + r"\s*,\s*import\.meta\.url\s*\)"

_TOKENS_BASE = re.compile("|".join([*_STRINGS, _COMMENT, _IMPORT_ALL, _EXPORT_CLAUSE]), re.DOTALL)
_TOKENS_REQ = re.compile("|".join([*_STRINGS, _COMMENT, _IMPORT_ALL, _EXPORT_CLAUSE, _REQUIRE_CALL]), re.DOTALL)
_TOKENS_URL = re.compile("|".join([*_STRINGS, _COMMENT, _URL_CALL, _IMPORT_ALL, _EXPORT_CLAUSE]), re.DOTALL)
_TOKENS_ALL = re.compile(
    "|".join([*_STRINGS, _COMMENT, _URL_CALL, _IMPORT_ALL, _EXPORT_CLAUSE, _REQUIRE_CALL]), re.DOTALL
)


def is_relative_specifier(specifier: str) -> bool:
    return bool(specifier) and specifier[0] == "." and (specifier.startswith(("./", "../")) or specifier in (".", ".."))


def is_member_access(text: str, position: int) -> bool:
    return position > 0 and ((prev := text[position - 1]).isalnum() or prev in MEMBER_ACCESS_CHARACTERS)


def _is_type_only_statement(statement: str) -> bool:
    if TOP_LEVEL_TYPE_IMPORT.match(statement) is not None:
        return True
    named = NAMED_ONLY_IMPORT.match(statement)
    if named is None:
        return False
    items = [item.strip() for item in named.group("body").split(",") if item.strip()]
    return bool(items) and all(TYPE_NAMED_SPECIFIER.fullmatch(item) is not None for item in items)


def _select_pattern(text: str) -> re.Pattern[str] | None:
    has_imp = "import" in text
    has_req = "require" in text
    if not has_imp and not has_req and "export" not in text:
        return None
    has_url = has_imp and "import.meta.url" in text
    if has_url:
        return _TOKENS_ALL if has_req else _TOKENS_URL
    return _TOKENS_REQ if has_req else _TOKENS_BASE


def _all_specifiers(text: str, *, runtime_only: bool = False) -> Iterator[tuple[str, int]]:
    pattern = _select_pattern(text)
    if pattern is None:
        return
    line, previous_start = 1, 0
    for token in pattern.finditer(text):
        group = token.lastgroup
        if group is None or group not in _SPECIFIER_GROUPS:
            continue
        specifier = token.group(group)
        if not isinstance(specifier, str) or TEMPLATE_INTERPOLATION in specifier:
            continue
        start = token.start()
        if is_member_access(text, start) or (runtime_only and _is_type_only_statement(token.group(0))):
            continue
        line += text.count("\n", previous_start, start)
        previous_start = start
        yield specifier, line


def raw_script_specifiers(text: str) -> list[tuple[str, int]]:
    return list(_all_specifiers(text))


def relative_specifiers(text: str) -> Iterator[tuple[str, int]]:
    for specifier, line in _all_specifiers(text):
        if is_relative_specifier(specifier):
            yield specifier, line


def script_external_imports(text: str, *, runtime_only: bool = False) -> list[tuple[str, int]]:
    return [
        (specifier, line)
        for specifier, line in _all_specifiers(text, runtime_only=runtime_only)
        if not is_relative_specifier(specifier)
    ]


def script_named_at(lines: list[str], line: int) -> list[str] | None:
    match = _NAMED_IMPORT.match("\n".join(lines[max(line - 1, 0) : line - 1 + MAX_NAMED_IMPORT_LINES]))
    return None if match is None else [m[1] for spec in match[1].split(",") if (m := _NAMED_SPEC.match(spec.strip()))]


def encode_script_named_imports(text: str, specs: list[tuple[str, int]] | None = None) -> str:
    found = raw_script_specifiers(text) if specs is None else specs
    if not found:
        return ""
    lines = text.splitlines()
    rows = [
        f"{ln}:{','.join(names)}"
        for ln in dict.fromkeys(line for _, line in found)
        if (names := script_named_at(lines, ln)) is not None
    ]
    return f"\n{'\n'.join(rows)}\n" if rows else ""
