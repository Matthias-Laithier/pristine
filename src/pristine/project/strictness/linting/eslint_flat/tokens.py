import re

type Token = tuple[str, str]
type AliasBinding = tuple[str, str | None]

DECLARATION_KEYWORDS = frozenset({"const", "let", "var"})
DEFAULT_ALIASES: dict[str, str] = {
    "tseslint": "tseslint",
    "js": "js",
    "eslint": "js",
    "reactHooks": "react-hooks",
    "jsxA11y": "jsx-a11y",
    "reactRefresh": "react-refresh",
    "prettier": "prettier",
    "eslintConfigPrettier": "prettier",
    "defineConfig": "defineConfig",
    "globalIgnores": "globalIgnores",
}
PACKAGE_ROLES: dict[str, str] = {
    "typescript-eslint": "tseslint",
    "@eslint/js": "js",
    "eslint-plugin-react-hooks": "react-hooks",
    "eslint-plugin-jsx-a11y": "jsx-a11y",
    "eslint-plugin-react-refresh": "react-refresh",
    "eslint-config-prettier": "prettier",
    "eslint-config-prettier/flat": "prettier",
}
NAMED_ROLES: dict[tuple[str, str], str] = {
    ("eslint/config", "defineConfig"): "defineConfig",
    ("eslint/config", "globalIgnores"): "globalIgnores",
    ("typescript-eslint", "config"): "defineConfig",
    ("typescript-eslint", "configs"): "tseslint-configs",
}
TOKEN_PATTERN = re.compile(
    r"\s+|//[^\n]*|/\*[\s\S]*?\*/"
    r"|(?P<DSTR>\"(?:\\.|[^\"\\\n])*\")"
    r"|(?P<SSTR>'(?:\\.|[^'\\\n])*')"
    r"|(?P<BSTR>`[^`\\$]*`)"
    r"|(?P<DYN>`(?:\\.|[^`\\])*`|=>)"
    r"|(?P<SPREAD>\.\.\.)"
    r"|(?P<NUM>\d+(?:\.\d+)?)"
    r"|(?P<ID>[A-Za-z_$][A-Za-z0-9_$]*)"
    r"|(?P<PUNCT>[{}()\[\]:,.;=?])"
    r"|(?P<OTHER>\S)"
)
STRING_KINDS = frozenset({"DSTR", "SSTR", "BSTR"})
DEFAULT_IMPORT_SPAN = 3
STAR_IMPORT_SPAN = 5
REQUIRE_SPAN = 6
AS_SPAN = 2
TAIL_SPAN = 3


def tokenize(text: str) -> list[Token]:
    return [
        ("STR", match.group()[1:-1]) if kind in STRING_KINDS else (kind, match.group())
        for match in TOKEN_PATTERN.finditer(text)
        if (kind := match.lastgroup) is not None
    ]


def _named_import_bindings(tokens: list[Token], start: int, end: int, package: str) -> list[AliasBinding]:
    bindings: list[AliasBinding] = []
    pos = start
    while pos < end:
        if tokens[pos][0] != "ID":
            pos += 1
            continue
        has_alias = pos + AS_SPAN < end and tokens[pos + 1] == ("ID", "as") and tokens[pos + AS_SPAN][0] == "ID"
        local = tokens[pos + AS_SPAN][1] if has_alias else tokens[pos][1]
        bindings.append((local, NAMED_ROLES.get((package, tokens[pos][1]))))
        pos += TAIL_SPAN if has_alias else 1
    return bindings


def _read_named_import(tokens: list[Token], index: int, limit: int) -> tuple[int, list[AliasBinding]]:
    end = next((pos for pos in range(index, limit) if tokens[pos] == ("PUNCT", "}")), limit)
    if end + AS_SPAN < limit and tokens[end + 1] == ("ID", "from") and tokens[end + AS_SPAN][0] == "STR":
        return end + TAIL_SPAN, _named_import_bindings(tokens, index, end, tokens[end + AS_SPAN][1])
    return end + 1, []


def _read_import(tokens: list[Token], index: int, limit: int) -> tuple[int, list[AliasBinding]]:
    if index >= limit:
        return index, []
    if tokens[index] == ("ID", "type"):
        return index + 1, []
    if (
        index + DEFAULT_IMPORT_SPAN <= limit
        and tokens[index][0] == "ID"
        and tokens[index + 1] == ("ID", "from")
        and tokens[index + AS_SPAN][0] == "STR"
    ):
        return index + DEFAULT_IMPORT_SPAN, [(tokens[index][1], PACKAGE_ROLES.get(tokens[index + AS_SPAN][1]))]
    if (
        index + STAR_IMPORT_SPAN <= limit
        and tokens[index] == ("OTHER", "*")
        and tokens[index + 1] == ("ID", "as")
        and tokens[index + AS_SPAN][0] == "ID"
        and tokens[index + DEFAULT_IMPORT_SPAN] == ("ID", "from")
        and tokens[index + STAR_IMPORT_SPAN - 1][0] == "STR"
    ):
        binding = (tokens[index + AS_SPAN][1], PACKAGE_ROLES.get(tokens[index + STAR_IMPORT_SPAN - 1][1]))
        return index + STAR_IMPORT_SPAN, [binding]
    return _read_named_import(tokens, index + 1, limit) if tokens[index] == ("PUNCT", "{") else (index, [])


def _read_require(tokens: list[Token], index: int, limit: int) -> tuple[int, list[AliasBinding]]:
    if (
        index + REQUIRE_SPAN <= limit
        and tokens[index][0] == "ID"
        and tokens[index + 1] == ("PUNCT", "=")
        and tokens[index + AS_SPAN] == ("ID", "require")
        and tokens[index + DEFAULT_IMPORT_SPAN] == ("PUNCT", "(")
        and tokens[index + STAR_IMPORT_SPAN - 1][0] == "STR"
        and tokens[index + STAR_IMPORT_SPAN] == ("PUNCT", ")")
    ):
        return index + REQUIRE_SPAN, [(tokens[index][1], PACKAGE_ROLES.get(tokens[index + STAR_IMPORT_SPAN - 1][1]))]
    return index, []


def _apply_bindings(aliases: dict[str, str], bindings: list[AliasBinding]) -> None:
    for local, role in bindings:
        if role is not None:
            aliases[local] = role
        else:
            aliases.pop(local, None)


def extract_aliases(tokens: list[Token], limit: int) -> dict[str, str]:
    aliases = dict(DEFAULT_ALIASES)
    index = 0
    while index < limit:
        kind, value = tokens[index]
        if kind == "ID" and value == "import":
            index, bindings = _read_import(tokens, index + 1, limit)
        elif kind == "ID" and value in DECLARATION_KEYWORDS:
            index, bindings = _read_require(tokens, index + 1, limit)
        else:
            index, bindings = index + 1, []
        if bindings:
            _apply_bindings(aliases, bindings)
    return aliases
