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

_TOKENS_IMP = re.compile("|".join([*_STRINGS, _COMMENT, _IMPORT_ALL]), re.DOTALL)
_TOKENS_EXP = re.compile("|".join([*_STRINGS, _COMMENT, _EXPORT_CLAUSE]), re.DOTALL)
_TOKENS_IMP_REQ = re.compile("|".join([*_STRINGS, _COMMENT, _IMPORT_ALL, _REQUIRE_CALL]), re.DOTALL)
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


def _select_pattern_and_limit(text: str) -> tuple[re.Pattern[str] | None, int]:
    last_imp = text.rfind("import")
    last_req = text.rfind("require")
    last_from = text.rfind("from")
    last_exp = text.rfind("export", 0, last_from) if last_from > 0 else -1
    if last_imp < 0 and last_req < 0 and last_exp < 0:
        return None, -1
    limit = max(last_imp, last_req, last_exp)
    if last_imp >= 0 and "import.meta.url" in text:
        limit = max(limit, text.rfind("import.meta.url"))
        return (_TOKENS_ALL if last_req >= 0 else _TOKENS_URL), limit
    if last_req >= 0:
        return (_TOKENS_REQ if last_exp >= 0 else _TOKENS_IMP_REQ), limit
    if last_exp >= 0:
        return (_TOKENS_BASE if last_imp >= 0 else _TOKENS_EXP), limit
    return _TOKENS_IMP, limit


def _scan_specifiers(text: str, *, runtime_only: bool = False) -> list[tuple[str, int]]:
    pattern, limit = _select_pattern_and_limit(text)
    if pattern is None:
        return []
    out: list[tuple[str, int]] = []
    append, count_nl = out.append, text.count
    line, previous_start = 1, 0
    for token in pattern.finditer(text):
        start = token.start()
        if start > limit:
            break
        group = token.lastgroup
        if group is None:
            continue
        specifier = token.group(group)
        if not isinstance(specifier, str) or TEMPLATE_INTERPOLATION in specifier:
            continue
        if start > 0 and ((prev := text[start - 1]).isalnum() or prev in "_$."):
            continue
        if runtime_only and _is_type_only_statement(token.group(0)):
            continue
        line += count_nl("\n", previous_start, start)
        previous_start = start
        append((specifier, line))
    return out


def raw_script_specifiers(text: str) -> list[tuple[str, int]]:
    return _scan_specifiers(text)


def relative_specifiers(text: str) -> Iterator[tuple[str, int]]:
    for specifier, line in _scan_specifiers(text):
        if is_relative_specifier(specifier):
            yield specifier, line


def script_external_imports(text: str, *, runtime_only: bool = False) -> list[tuple[str, int]]:
    return [
        (specifier, line)
        for specifier, line in _scan_specifiers(text, runtime_only=runtime_only)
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
