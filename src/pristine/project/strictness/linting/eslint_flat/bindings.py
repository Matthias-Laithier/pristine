from pristine.project.strictness.linting.eslint_flat.tokens import AS_SPAN, DECLARATION_KEYWORDS, Token

EXPORT_DEFAULT = [("ID", "export"), ("ID", "default")]
MODULE_EXPORTS = [("ID", "module"), ("PUNCT", "."), ("ID", "exports"), ("PUNCT", "=")]
TRAILING_KEYWORDS = frozenset({"as", "satisfies"})
BOOL_LITERALS: dict[str, bool] = {"true": True, "false": False}
SEVERITY_DIGITS: dict[str, int] = {"0": 0, "1": 1, "2": 2}
CLOSE_BY_OPEN = {"{": "}", "[": "]", "(": ")"}


def scalar_literal(token: Token) -> tuple[bool, object]:
    if token[0] == "STR":
        return True, token[1]
    if token[0] == "NUM" and token[1] in SEVERITY_DIGITS:
        return True, SEVERITY_DIGITS[token[1]]
    if token[0] == "ID" and token[1] in BOOL_LITERALS:
        return True, BOOL_LITERALS[token[1]]
    return False, None


def skip_balanced_end(tokens: list[Token], index: int, open_char: str) -> int | None:
    if index >= len(tokens) or tokens[index] != ("PUNCT", open_char):
        return None
    close_char, depth, pos = CLOSE_BY_OPEN[open_char], 1, index + 1
    while depth > 0:
        if pos >= len(tokens):
            return None
        token = tokens[pos]
        pos += 1
        depth += 1 if token == ("PUNCT", open_char) else -1 if token == ("PUNCT", close_char) else 0
    return pos


def skip_until_end(tokens: list[Token], index: int, stops: frozenset[Token]) -> int | None:
    pos: int | None = index
    while pos is not None and pos < len(tokens):
        token = tokens[pos]
        if token in stops:
            return pos
        pos = skip_balanced_end(tokens, pos, token[1]) if token[0] == "PUNCT" and token[1] in CLOSE_BY_OPEN else pos + 1
    return None


def is_trailing_delimiter(token: Token | None) -> bool:
    return token is None or token == ("PUNCT", ";") or (token[0] == "ID" and token[1] in TRAILING_KEYWORDS)


def find_export_statement(tokens: list[Token]) -> tuple[int, int] | None:
    default_len, cjs_len = len(EXPORT_DEFAULT), len(MODULE_EXPORTS)
    for index in range(len(tokens)):
        if tokens[index : index + default_len] == EXPORT_DEFAULT:
            return index, index + default_len
        if tokens[index : index + cjs_len] == MODULE_EXPORTS:
            return index, index + cjs_len
    return None


def _binding_value_index(tokens: list[Token], index: int, limit: int) -> int | None:
    if index >= limit:
        return None
    if tokens[index] == ("PUNCT", "="):
        return index + 1
    if tokens[index] != ("PUNCT", ":"):
        return None
    for pos in range(index + 1, limit):
        if tokens[pos] == ("PUNCT", "="):
            return pos + 1
        if tokens[pos] in {("PUNCT", ";"), ("ID", "export")}:
            return None
    return None


def resolve_local_binding(tokens: list[Token], export_start: int, export_value: int) -> tuple[int, int | None]:
    after = tokens[export_value + 1] if export_value + 1 < len(tokens) else None
    if export_value >= len(tokens) or tokens[export_value][0] != "ID" or not is_trailing_delimiter(after):
        return export_value, None
    name = tokens[export_value][1]
    for index in range(export_start - AS_SPAN):
        if (
            tokens[index][0] == "ID"
            and tokens[index][1] in DECLARATION_KEYWORDS
            and tokens[index + 1] == ("ID", name)
            and (value_index := _binding_value_index(tokens, index + AS_SPAN, export_start)) is not None
        ):
            return value_index, export_start
    return export_value, None


def _skip_type_assertion(tokens: list[Token], pos: int, limit: int) -> int | None:
    while pos < limit and tokens[pos] != ("PUNCT", ";"):
        if tokens[pos] in {("PUNCT", "("), ("PUNCT", "=")}:
            return None
        pos += 1
    return pos


def has_valid_tail(tokens: list[Token], index: int, bound_end: int | None) -> bool:
    token = tokens[index] if index < len(tokens) else None
    if bound_end is None:
        return is_trailing_delimiter(token)
    pos: int | None = index
    if index < bound_end and tokens[index][0] == "ID" and tokens[index][1] in TRAILING_KEYWORDS:
        pos = _skip_type_assertion(tokens, index + 1, bound_end)
    return pos is not None and (pos == bound_end or (pos + 1 == bound_end and tokens[pos] == ("PUNCT", ";")))
