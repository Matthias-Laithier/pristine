import re

MIN_FIELDS = 3
EMPTY_BASES: frozenset[str] = frozenset[str]()
type ExtractedType = tuple[str, int, frozenset[str], frozenset[str]]
JS_NOISE = re.compile(r'"(?:\\.|[^"\\\n])*"|\'(?:\\.|[^\'\\\n])*\'|`(?:\\.|[^`\\])*`|(//[^\n]*|/\*[\s\S]*?\*/)')
DECL_RE = re.compile(r"(?:^|\n)(?:export[ \t]+)?(declare[ \t]+)?(interface|type)[ \t]+([A-Za-z_$][\w$]*)")
IDENT_RE = re.compile(r"[A-Za-z_$][\w$]*")
EXTENDS_RE = re.compile(r"extends\b")
CONTINUATION_PREV = frozenset({":", "|", "&", "="})
CONTINUATION_NEXT = frozenset({"|", "&", "?", ":"})
OPEN_TO_DEPTH = {"{": 0, "(": 1, "[": 2, "<": 3}
CLOSE_TO_DEPTH = {"}": 0, ")": 1, "]": 2, ">": 3}
WHITESPACE = " \t\r\n"


def _strip_noise(text: str) -> str:
    return JS_NOISE.sub(lambda match: "\n" * match.group(0).count("\n") or " ", text)


def _skip_ws(text: str, pos: int) -> int:
    limit = len(text)
    while pos < limit and text[pos] in WHITESPACE:
        pos += 1
    return pos


def _skip_balanced(text: str, pos: int, open_ch: str, close_ch: str) -> int:
    limit = len(text)
    if pos >= limit or text[pos] != open_ch:
        return pos
    depth = 0
    while pos < limit:
        if open_ch == "<" and text[pos : pos + 2] == "=>":
            pos += 2
            continue
        depth += (text[pos] == open_ch) - (text[pos] == close_ch)
        if depth == 0:
            return pos + 1
        pos += 1
    return -1


def _strip_angles(raw: str) -> str:
    cleaned: list[str] = []
    pos, limit = 0, len(raw)
    while pos < limit:
        if raw[pos] != "<":
            cleaned.append(raw[pos])
            pos += 1
            continue
        pos = _skip_balanced(raw, pos, "<", ">")
        if pos < 0:
            break
    return "".join(cleaned)


def _parse_extends(raw: str) -> frozenset[str]:
    return frozenset(
        token
        for part in _strip_angles(raw).split(",")
        if (token := part.strip().rsplit(".", 1)[-1]) and IDENT_RE.fullmatch(token)
    )


def _scan_to_brace(text: str, pos: int) -> int:
    limit = len(text)
    while pos < limit and text[pos] not in "{;=":
        pos = _skip_balanced(text, pos, "<", ">") if text[pos] == "<" else pos + 1
        if pos < 0:
            return -1
    return pos


def _interface_header(text: str, pos: int) -> tuple[int, frozenset[str]] | None:
    pos = _skip_balanced(text, _skip_ws(text, pos), "<", ">")
    if pos < 0:
        return None
    pos = _skip_ws(text, pos)
    bases = EMPTY_BASES
    if (ext := EXTENDS_RE.match(text, pos)) is not None:
        end = _scan_to_brace(text, ext.end())
        if end < 0:
            return None
        bases, pos = _parse_extends(text[ext.end() : end]), end
    return (pos, bases) if pos < len(text) and text[pos] == "{" else None


def _type_alias_header(text: str, pos: int) -> tuple[int, frozenset[str]] | None:
    pos = _skip_balanced(text, _skip_ws(text, pos), "<", ">")
    if pos < 0:
        return None
    pos = _skip_ws(text, pos)
    if pos >= len(text) or text[pos] != "=":
        return None
    pos = _skip_ws(text, pos + 1)
    if pos < len(text) and text[pos] == "{":
        return pos, EMPTY_BASES
    return None


def _try_read_field(body: str, pos: int) -> tuple[str | None, int, bool]:
    match = IDENT_RE.match(body, pos)
    if match is None:
        return None, pos, False
    ident, end = match.group(0), match.end()
    if ident == "readonly" and end < len(body) and body[end] in WHITESPACE:
        return None, _skip_ws(body, end), True
    if ident == "new" and end < len(body) and body[end] in " \t\r\n(<":
        return None, end, False
    cur = _skip_ws(body, end)
    if cur < len(body) and body[cur] == "?":
        cur = _skip_ws(body, cur + 1)
    if cur < len(body) and body[cur] == ":":
        return ident, cur + 1, False
    return None, end, False


def _advance_type_char(body: str, pos: int, depths: list[int], last_ch: str) -> tuple[int, bool, str]:
    if body[pos : pos + 2] == "=>":
        return pos + 2, False, ">"
    ch = body[pos]
    if (open_idx := OPEN_TO_DEPTH.get(ch)) is not None:
        depths[open_idx] += 1
        return pos + 1, False, ch
    if (close_idx := CLOSE_TO_DEPTH.get(ch)) is not None:
        depths[close_idx] = max(0, depths[close_idx] - 1)
        return pos + 1, False, ch
    at_top = not any(depths)
    if at_top and ch in ";,":
        return pos + 1, True, ch
    if at_top and ch == "\n":
        nxt = _skip_ws(body, pos + 1)
        is_cont = last_ch in CONTINUATION_PREV or (nxt < len(body) and body[nxt] in CONTINUATION_NEXT)
        return pos + 1, not is_cont, last_ch
    return pos + 1, False, last_ch if ch in WHITESPACE else ch


def _skip_member_sep(body: str, pos: int) -> int:
    limit = len(body)
    while pos < limit and body[pos] in " \t\r\n;,":
        pos += 1
    return pos


def _extract_body_fields(body: str) -> frozenset[str]:
    depths = [0, 0, 0, 0]
    expecting, last_ch, pos, limit = True, "", 0, len(body)
    fields: set[str] = set()
    while pos < limit:
        if any(depths) or not expecting:
            pos, expecting, last_ch = _advance_type_char(body, pos, depths, last_ch)
            continue
        pos = _skip_member_sep(body, pos)
        if pos >= limit:
            break
        if body[pos] in "([<":
            expecting = False
            continue
        name, pos, expecting = _try_read_field(body, pos)
        if name is not None:
            fields.add(name)
            last_ch = ":"
    return frozenset(fields)


def extract_script_types(text: str) -> list[ExtractedType]:
    if "interface " not in text and "type " not in text:
        return []
    cleaned = _strip_noise(text)
    extracted: list[ExtractedType] = []
    for match in DECL_RE.finditer(cleaned):
        if match.group(1) is not None:
            continue
        kind, name = match.group(2), match.group(3)
        header = (
            _interface_header(cleaned, match.end()) if kind == "interface" else _type_alias_header(cleaned, match.end())
        )
        if header is None:
            continue
        brace_start, bases = header
        brace_end = _skip_balanced(cleaned, brace_start, "{", "}")
        if brace_end < 0:
            continue
        fields = _extract_body_fields(cleaned[brace_start + 1 : brace_end - 1])
        if len(fields) >= MIN_FIELDS:
            line = cleaned.count("\n", 0, match.start(2)) + 1
            extracted.append((name, line, fields, bases))
    return extracted
