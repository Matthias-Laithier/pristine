import re
from collections.abc import Iterator
from pathlib import PurePath

lazy from tree_sitter import Node

from pristine.checks.definitions import FileCheck
from pristine.checks.prefilters import mentions_any, requiring
from pristine.files.path_roles import is_test_path
from pristine.reports.findings import Finding, Severity
from pristine.services.grammars import SCRIPT_LANGUAGES
from pristine.syntax.calls import callee_of
from pristine.syntax.parsing import ParsedFile, line_of, node_text

CHECK_ID = "STR-17"
DECLARATION_SUFFIXES = (".d.ts", ".d.mts", ".d.cts")
CLASS_HELPER_NAMES = frozenset({"cn", "clsx", "classNames", "classnames", "twMerge", "twJoin", "cva"})
REQUIRED_TEXT = dict.fromkeys(SCRIPT_LANGUAGES, ("className", "style", *CLASS_HELPER_NAMES))
COMPARISON_OPS = frozenset({"==", "===", "!=", "!=="})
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


def _in_class_context(node: Node) -> bool:
    current, holder = node, node.parent
    while holder is not None:
        op = node_text(holder.child_by_field_name("operator")) if holder.type == "binary_expression" else None
        is_cond = holder.type == "ternary_expression" and current == holder.child_by_field_name("condition")
        if op in COMPARISON_OPS or is_cond or holder.type in CLASS_CONTEXT_STOPS:
            return False
        if holder.type == "jsx_attribute":
            return bool(holder.named_children) and node_text(holder.named_children[0]) == "className"
        if holder.type == "call_expression":
            return callee_of(holder).rsplit(".", 1)[-1] in CLASS_HELPER_NAMES
        current, holder = holder, holder.parent
    return False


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


def _conflict_group(utility: str) -> str | None:
    if (exact := EXACT_CONFLICT_GROUPS.get(utility)) is not None:
        return exact
    base = utility.lstrip("-")
    parts = base.split("-", 2)
    two = f"{parts[0]}-{parts[1]}" if len(parts) >= MIN_TWO_PART else base
    if base in {"space-x-reverse", "space-y-reverse"} or len(parts) < MIN_PAIR:
        return None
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


def _token_findings(path: str, line: int, tokens: list[str]) -> Iterator[Finding]:
    seen, reported = dict[tuple[str, str], str](), set[tuple[str, str]]()
    for token in tokens:
        variant, utility = _split_variant(token)
        if "[var(--" not in token.lower() and RAW_COLOR_PATTERN.search(token):
            yield _warn(path, line, f"arbitrary raw color '{token}'; use a theme color token or CSS variable")
        if len(utility) > 1 and (utility.startswith("!") or utility.endswith("!")):
            yield _warn(path, line, f"Tailwind !important override '{token}'; fix specificity or variants")
        if _is_magic_scale(utility):
            yield _warn(path, line, f"magic arbitrary Tailwind value '{token}'; use a design-system scale token")
        if (group := _conflict_group(utility.lstrip("!").rstrip("!"))) is None:
            continue
        key = (variant, group)
        if key not in seen:
            seen[key] = token
        elif key not in reported:
            reported.add(key)
            yield _warn(path, line, f"conflicting Tailwind utilities '{seen[key]}' and '{token}' in same literal")


def _is_static_template(node: Node) -> bool:
    return not any(child.type == "template_substitution" for child in node.named_children)


def _class_literal_findings(parsed: ParsedFile) -> Iterator[Finding]:
    for node in parsed.nodes_of("string", "template_string"):
        if (node.type == "template_string" and not _is_static_template(node)) or not _in_class_context(node):
            continue
        if len(raw := node_text(node) or "") >= MIN_PAIR and (tokens := raw[1:-1].split()):
            yield from _token_findings(parsed.path, line_of(node), tokens)


def _is_static_style_value(node: Node | None) -> bool:
    if node is None:
        return False
    if node.type == "string" or (node.type == "template_string" and _is_static_template(node)):
        return not (node_text(node) or "")[1:-1].strip().lower().startswith("var(--")
    arg = node.child_by_field_name("argument") if node.type == "unary_expression" else None
    is_num = arg is not None and arg.type == "number" and node_text(node.child_by_field_name("operator")) in {"-", "+"}
    return node.type == "number" or is_num


def _style_pair_finding(path: str, pair: Node) -> Finding | None:
    key = (node_text(pair.child_by_field_name("key")) or "").strip("\"'") if pair.type == "pair" else ""
    if key in STATIC_STYLE_PROPS and _is_static_style_value(pair.child_by_field_name("value")):
        return _warn(path, line_of(pair), f"static inline style '{key}'; use Tailwind utilities or CSS variables")
    return None


def _inline_style_findings(parsed: ParsedFile) -> Iterator[Finding]:
    for attr in parsed.nodes_of("jsx_attribute"):
        if len(attr.named_children) < MIN_PAIR or node_text(attr.named_children[0]) != "style":
            continue
        expr = attr.named_children[1]
        obj = expr.named_children[0] if expr.type == "jsx_expression" and expr.named_children else None
        if obj is None or obj.type != "object":
            continue
        yield from (f for pair in obj.named_children if (f := _style_pair_finding(parsed.path, pair)))


def check_tailwind_tokens(parsed: ParsedFile) -> list[Finding]:
    exempt = parsed.language not in SCRIPT_LANGUAGES or parsed.path.endswith(DECLARATION_SUFFIXES)
    if exempt or is_test_path(PurePath(parsed.path)):
        return []
    return [*_class_literal_findings(parsed), *_inline_style_findings(parsed)]


CHECK = FileCheck(
    check_id=CHECK_ID,
    title="Tailwind Design-Token Discipline",
    summary=(
        "Tailwind arbitrary raw colors, !important hacks, magic arbitrary scale values, conflicting utilities in the "
        "same static class literal, and static inline JSX style design-token properties. CSS variables, layout sizes, "
        "dynamic style expressions, tests, and .d.ts files are exempt."
    ),
    run=requiring(mentions_any(REQUIRED_TEXT), check_tailwind_tokens),
)
