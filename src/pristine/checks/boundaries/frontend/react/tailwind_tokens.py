import re
from collections.abc import Iterator
from functools import lru_cache

lazy from tree_sitter import Node

from pristine.checks.boundaries.frontend import jsx_nodes as jn
from pristine.checks.definitions import FileCheck
from pristine.reports.findings import Finding, Severity
from pristine.syntax.parsing import ParsedFile, line_of

CHECK_ID = "STR-17"
CLASS_CONTEXT_STOPS = frozenset({"statement_block", "program", "arrow_function", "function_expression"})
RAW_COLOR_PATTERN = re.compile(r"\[(?:#[0-9a-fA-F]{3,8}\b|(?:rgba?|hsla?|oklch)\()", re.IGNORECASE)
MAGIC_SCALE_PATTERN = re.compile(r"^-?(?:\d+(?:\.\d+)?|\.\d+)(?:px|rem)$", re.IGNORECASE)
EXEMPT_SCALE_VALUES = frozenset({"0px", "1px"})
EXEMPT_SCALE_PREFIXES = ("var(--", "calc(", "min(", "max(", "clamp(")
SCALE_PREFIXES = frozenset(
    {"p", "px", "py", "pt", "pr", "pb", "pl", "m", "mx", "my", "mt", "mr", "mb", "ml"}
    | {"gap", "gap-x", "gap-y", "space-x", "space-y", "text", "leading", "tracking"}
    | {"rounded", "rounded-t", "rounded-b", "rounded-l", "rounded-r"}
)
EXACT_CONFLICT_GROUPS = (
    {"rounded": "rounded"}
    | dict.fromkeys(("block", "inline-block", "inline", "flex", "inline-flex", "grid", "inline-grid"), "display")
    | dict.fromkeys(("hidden", "table", "contents"), "display")
    | dict.fromkeys(("static", "fixed", "absolute", "relative", "sticky"), "position")
    | dict.fromkeys(("text-left", "text-center", "text-right", "text-justify", "text-start", "text-end"), "text-align")
    | dict.fromkeys(("text-xs", "text-sm", "text-base", "text-lg", "text-xl", "text-2xl", "text-3xl"), "text-size")
    | dict.fromkeys(("text-4xl", "text-5xl", "text-6xl", "text-7xl", "text-8xl", "text-9xl"), "text-size")
    | dict.fromkeys(("font-thin", "font-extralight", "font-light", "font-normal", "font-medium"), "font-weight")
    | dict.fromkeys(("font-semibold", "font-bold", "font-extrabold", "font-black"), "font-weight")
)
TWO_PART_PREFIXES = frozenset(
    {"gap-x", "gap-y", "space-x", "space-y", "min-w", "max-w", "min-h", "max-h"}
    | {"rounded-t", "rounded-b", "rounded-l", "rounded-r", "rounded-tl", "rounded-tr", "rounded-bl", "rounded-br"}
)
SINGLE_PREFIXES = frozenset(
    {"p", "px", "py", "pt", "pr", "pb", "pl", "ps", "pe", "m", "mx", "my", "mt", "mr", "mb", "ml", "ms", "me"}
    | {"gap", "w", "h", "z", "opacity"}
)
ROUNDED_SIZES = frozenset({"none", "xs", "sm", "md", "lg", "xl", "2xl", "3xl", "full"})
BG_NON_COLOR_EXACT = frozenset(
    {"none", "auto", "cover", "contain", "bottom", "center", "left", "left-bottom", "left-top", "right"}
    | {"right-bottom", "right-top", "top", "top-left", "top-right", "bottom-left", "bottom-right"}
    | {"repeat", "no-repeat", "repeat-x", "repeat-y", "repeat-round", "repeat-space", "fixed", "local", "scroll"}
)
BG_STYLE_PREFIXES = tuple(
    f"{p}-" for p in ("opacity", "gradient", "linear", "radial", "conic", "clip", "origin", "blend", "size", "position")
)
BG_NON_COLOR_PREFIXES = BG_STYLE_PREFIXES + ("[url(", "[length:", "[position:")
STATIC_STYLE_PROPS = frozenset(
    {"color", "backgroundColor", "background", "padding", "paddingTop", "paddingBottom", "paddingLeft"}
    | {"paddingRight", "margin", "marginTop", "marginBottom", "marginLeft", "marginRight"}
    | {"fontSize", "borderRadius", "gap", "boxShadow"}
)
MIN_TWO_PART, MIN_PAIR = 3, 2


def _warn(path: str, line: int, message: str) -> Finding:
    return Finding(path, line, CHECK_ID, Severity.WARNING, message)


def _split_variant(token: str) -> tuple[str, str]:
    depth, last_colon = 0, -1
    for index, ch in enumerate(token):
        if ch == "[":
            depth += 1
        elif ch == "]" and depth > 0:
            depth -= 1
        elif ch == ":" and depth == 0:
            last_colon = index
    return (token[: last_colon + 1], token[last_colon + 1 :]) if last_colon >= 0 else ("", token)


@lru_cache(maxsize=1024)
def _conflict_group(utility: str) -> str | None:
    if (exact := EXACT_CONFLICT_GROUPS.get(utility)) is not None:
        return exact
    parts = (base := utility.lstrip("-")).split("-", 2)
    if len(parts) < MIN_PAIR or base in {"space-x-reverse", "space-y-reverse"}:
        return None
    two = f"{parts[0]}-{parts[1]}" if len(parts) >= MIN_TWO_PART else base
    if two in TWO_PART_PREFIXES:
        return two
    head, rest = parts[0], base[len(parts[0]) + 1 :]
    if head in SINGLE_PREFIXES:
        return head
    is_round = head == "rounded" and (rest in ROUNDED_SIZES or rest.startswith("["))
    is_bg = head == "bg" and rest and rest not in BG_NON_COLOR_EXACT and not rest.startswith(BG_NON_COLOR_PREFIXES)
    return "rounded" if is_round else ("bg-color" if is_bg else None)


def _is_magic_scale(utility: str) -> bool:
    prefix, has_arb, rest = utility.lstrip("!").rstrip("!").lstrip("-").partition("-[")
    val, sep, _ = rest.lower().partition("]")
    exempt = val in EXEMPT_SCALE_VALUES or val.startswith(EXEMPT_SCALE_PREFIXES)
    return bool(has_arb and sep and not exempt and MAGIC_SCALE_PATTERN.fullmatch(val)) and prefix in SCALE_PREFIXES


def _bracket_findings(path: str, line: int, token: str, utility: str) -> Iterator[Finding]:
    if "[var(--" not in token.lower() and RAW_COLOR_PATTERN.search(token):
        yield _warn(path, line, f"arbitrary raw color '{token}'; use a theme color token or CSS variable")
    if _is_magic_scale(utility):
        yield _warn(path, line, f"magic arbitrary Tailwind value '{token}'; use a design-system scale token")


def _token_findings(path: str, line: int, tokens: list[str]) -> Iterator[Finding]:
    seen, reported = dict[tuple[str, str], str](), set[tuple[str, str]]()
    check_conflicts = len(tokens) >= MIN_PAIR
    for token in tokens:
        variant, colon, utility = token.rpartition(":")
        variant, utility = _split_variant(token) if colon and "[" in token else (variant + colon, utility)
        if "[" in token:
            yield from _bracket_findings(path, line, token, utility)
        has_bang = "!" in utility
        if has_bang and len(utility) > 1 and (utility.startswith("!") or utility.endswith("!")):
            yield _warn(path, line, f"Tailwind !important override '{token}'; fix specificity or variants")
        if not check_conflicts:
            continue
        clean = utility.lstrip("!").rstrip("!") if has_bang else utility
        if (group := _conflict_group(clean)) is None:
            continue
        key = (variant, group)
        if key not in seen:
            seen[key] = token
        elif key not in reported:
            reported.add(key)
            yield _warn(path, line, f"conflicting Tailwind utilities '{seen[key]}' and '{token}' in same literal")


def _class_literal_findings(parsed: ParsedFile) -> Iterator[Finding]:
    for node in parsed.nodes_of("string", "template_string"):
        if node.type == "template_string" and not jn.is_static_template(node):
            continue
        if len(raw := parsed.text_of(node) or "") < MIN_PAIR or not (tokens := raw[1:-1].split()):
            continue
        if len(tokens) == 1 and "[" not in tokens[0] and "!" not in tokens[0]:
            continue
        if jn.in_class_context(parsed, node, CLASS_CONTEXT_STOPS):
            yield from _token_findings(parsed.path, line_of(node), tokens)


def _is_static_style_value(parsed: ParsedFile, node: Node | None) -> bool:
    if node is None:
        return False
    if node.type == "string" or (node.type == "template_string" and jn.is_static_template(node)):
        return not (parsed.text_of(node) or "")[1:-1].strip().lower().startswith("var(--")
    arg = node.child_by_field_name("argument") if node.type == "unary_expression" else None
    is_num = (
        arg is not None and arg.type == "number" and parsed.text_of(node.child_by_field_name("operator")) in {"-", "+"}
    )
    return node.type == "number" or is_num


def _style_pair_finding(parsed: ParsedFile, pair: Node) -> Finding | None:
    key = (parsed.text_of(pair.child_by_field_name("key")) or "").strip("\"'") if pair.type == "pair" else ""
    if key in STATIC_STYLE_PROPS and _is_static_style_value(parsed, pair.child_by_field_name("value")):
        return _warn(
            parsed.path, line_of(pair), f"static inline style '{key}'; use Tailwind utilities or CSS variables"
        )
    return None


def _inline_style_findings(parsed: ParsedFile) -> Iterator[Finding]:
    for attr in parsed.nodes_of("jsx_attribute"):
        if attr.named_child_count < MIN_PAIR or parsed.text_of(attr.named_child(0)) != "style":
            continue
        expr = attr.named_child(1)
        obj = (
            expr.named_child(0)
            if expr is not None and expr.type == "jsx_expression" and expr.named_child_count
            else None
        )
        if obj is None or obj.type != "object":
            continue
        yield from (f for pair in obj.named_children if (f := _style_pair_finding(parsed, pair)))


def check_tailwind_tokens(parsed: ParsedFile) -> list[Finding]:
    if not jn.is_eligible(parsed, jn.SCRIPT_LANGUAGES_SET, skip_tests=True):
        return []
    findings: list[Finding] = []
    if "className" in parsed.text or any(name in parsed.text for name in jn.CLASS_HELPER_NAMES):
        findings.extend(_class_literal_findings(parsed))
    if "jsx_attribute" in parsed.nodes_by_type and "style" in parsed.text:
        findings.extend(_inline_style_findings(parsed))
    return findings


CHECK = FileCheck(
    check_id=CHECK_ID,
    title="Tailwind Design-Token Discipline",
    summary=(
        "Tailwind arbitrary raw colors, !important hacks, magic arbitrary scale values, conflicting utilities in the "
        "same static class literal, and static inline JSX style design-token properties. CSS variables, layout sizes, "
        "dynamic style expressions, tests, and .d.ts files are exempt."
    ),
    run=check_tailwind_tokens,
)
