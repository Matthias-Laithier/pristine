import re

type Token = tuple[str, str]
type AliasBinding = tuple[str, str | None]

DECLARATION_KEYWORDS = frozenset({"const", "let", "var"})
TRAILING_KEYWORDS = frozenset({"as", "satisfies"})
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
EXPORT_DEFAULT = [("ID", "export"), ("ID", "default")]
MODULE_EXPORTS = [("ID", "module"), ("PUNCT", "."), ("ID", "exports"), ("PUNCT", "=")]
DEFAULT_IMPORT_SPAN = 3
STAR_IMPORT_SPAN = 5
REQUIRE_SPAN = 6
AS_SPAN = 2
TAIL_SPAN = 3


def tokenize(text: str) -> list[Token]:
    return [
        ("STR", match.group()[1:-1]) if match.lastgroup in STRING_KINDS else (match.lastgroup, match.group())
        for match in TOKEN_PATTERN.finditer(text)
        if match.lastgroup is not None
    ]


def named_import_bindings(body: list[Token], package: str) -> list[AliasBinding]:
    bindings: list[AliasBinding] = []
    index = 0
    while index < len(body):
        if body[index][0] != "ID":
            index += 1
            continue
        has_alias = index + AS_SPAN < len(body) and body[index + 1] == ("ID", "as") and body[index + AS_SPAN][0] == "ID"
        local = body[index + AS_SPAN][1] if has_alias else body[index][1]
        bindings.append((local, NAMED_ROLES.get((package, body[index][1]))))
        index += TAIL_SPAN if has_alias else 1
    return bindings


def read_named_import(tokens: list[Token], index: int, limit: int) -> tuple[int, list[AliasBinding]]:
    end = next((pos for pos in range(index, limit) if tokens[pos] == ("PUNCT", "}")), limit)
    if end + AS_SPAN < limit and tokens[end + 1] == ("ID", "from") and tokens[end + AS_SPAN][0] == "STR":
        return end + TAIL_SPAN, named_import_bindings(tokens[index:end], tokens[end + AS_SPAN][1])
    return end + 1, []


def read_import(tokens: list[Token], index: int, limit: int) -> tuple[int, list[AliasBinding]]:
    if index < limit and tokens[index] == ("ID", "type"):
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
        and tokens[index : index + AS_SPAN] == [("OTHER", "*"), ("ID", "as")]
        and tokens[index + AS_SPAN][0] == "ID"
        and tokens[index + DEFAULT_IMPORT_SPAN] == ("ID", "from")
        and tokens[index + STAR_IMPORT_SPAN - 1][0] == "STR"
    ):
        binding = (tokens[index + AS_SPAN][1], PACKAGE_ROLES.get(tokens[index + STAR_IMPORT_SPAN - 1][1]))
        return index + STAR_IMPORT_SPAN, [binding]
    if index < limit and tokens[index] == ("PUNCT", "{"):
        return read_named_import(tokens, index + 1, limit)
    return index, []


def read_require(tokens: list[Token], index: int, limit: int) -> tuple[int, list[AliasBinding]]:
    if (
        index + REQUIRE_SPAN <= limit
        and tokens[index][0] == "ID"
        and tokens[index + 1 : index + STAR_IMPORT_SPAN - 1] == [("PUNCT", "="), ("ID", "require"), ("PUNCT", "(")]
        and tokens[index + STAR_IMPORT_SPAN - 1][0] == "STR"
        and tokens[index + STAR_IMPORT_SPAN] == ("PUNCT", ")")
    ):
        return index + REQUIRE_SPAN, [(tokens[index][1], PACKAGE_ROLES.get(tokens[index + STAR_IMPORT_SPAN - 1][1]))]
    return index, []


def apply_bindings(aliases: dict[str, str], bindings: list[AliasBinding]) -> dict[str, str]:
    updated = dict(aliases)
    for local, role in bindings:
        if role is not None:
            updated[local] = role
        else:
            updated.pop(local, None)
    return updated


def extract_aliases(tokens: list[Token], limit: int) -> dict[str, str]:
    aliases = dict(DEFAULT_ALIASES)
    index = 0
    while index < limit:
        token = tokens[index]
        if token == ("ID", "import"):
            index, bindings = read_import(tokens, index + 1, limit)
        elif token[0] == "ID" and token[1] in DECLARATION_KEYWORDS:
            index, bindings = read_require(tokens, index + 1, limit)
        else:
            index, bindings = index + 1, []
        if bindings:
            aliases = apply_bindings(aliases, bindings)
    return aliases


def is_trailing_delimiter(token: Token | None) -> bool:
    return token is None or token == ("PUNCT", ";") or (token[0] == "ID" and token[1] in TRAILING_KEYWORDS)


def find_export_index(tokens: list[Token]) -> int | None:
    default_len = len(EXPORT_DEFAULT)
    cjs_len = len(MODULE_EXPORTS)
    for index in range(len(tokens)):
        if tokens[index : index + default_len] == EXPORT_DEFAULT:
            return index + default_len
        if tokens[index : index + cjs_len] == MODULE_EXPORTS:
            return index + cjs_len
    return None


def resolve_local_binding(tokens: list[Token], export_index: int) -> int:
    if export_index >= len(tokens) or tokens[export_index][0] != "ID":
        return export_index
    after = tokens[export_index + 1] if export_index + 1 < len(tokens) else None
    if not is_trailing_delimiter(after):
        return export_index
    name = tokens[export_index][1]
    for index in range(export_index - AS_SPAN):
        if (
            tokens[index][0] == "ID"
            and tokens[index][1] in DECLARATION_KEYWORDS
            and tokens[index + 1 : index + TAIL_SPAN] == [("ID", name), ("PUNCT", "=")]
        ):
            return index + TAIL_SPAN
    return export_index
