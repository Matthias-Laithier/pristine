import re

lazy from tree_sitter import Node

from pristine.services.grammars import SCRIPT_LANGUAGES
from pristine.syntax.nodes import FUNCTION_KINDS, ParsedFile
from pristine.syntax.parsing import JSX_KINDS, node_text

DECLARATION_SUFFIXES = (".d.ts", ".d.mts", ".d.cts")
SCRIPT_LANGUAGES_SET = frozenset(SCRIPT_LANGUAGES)
JSX_LANGUAGES = frozenset({"tsx", "javascript"})
TS_LANGUAGES = frozenset({"typescript", "tsx"})
SCRIPT_FN_KINDS = ("function_declaration", "arrow_function", "function_expression")
JSX_OPENING_KINDS = ("jsx_opening_element", "jsx_self_closing_element")
HOC_WRAPPERS = frozenset({"memo", "React.memo", "forwardRef", "React.forwardRef"})
CLASS_HELPER_NAMES = frozenset({"cn", "clsx", "classNames", "classnames", "twMerge", "twJoin", "cva"})
COMPARISON_OPS = frozenset({"==", "===", "!=", "!=="})
FETCH_CALLEES = frozenset({"fetch", "window.fetch", "globalThis.fetch"})
HOOK_PREFIX_LEN = 3
_USE_HOOK_RE = re.compile(r"use[A-Z]")
TAILWIND_PREFIXES = frozenset(
    {"bg", "text", "border", "ring", "outline", "divide", "from", "via", "to", "fill", "stroke", "accent", "caret"}
    | {"decoration", "shadow", "p", "px", "py", "pt", "pr", "pb", "pl", "ps", "pe", "m", "mx", "my", "mt", "mr", "mb"}
    | {"ml", "ms", "me", "gap", "gap-x", "gap-y", "space-x", "space-y", "w", "h", "size", "min-w", "max-w", "min-h"}
    | {"max-h", "top", "right", "bottom", "left", "inset", "inset-x", "inset-y", "z", "grid-cols", "grid-rows"}
    | {"col-span", "row-span", "rounded", "rounded-t", "rounded-b", "rounded-l", "rounded-r", "opacity", "font"}
    | {"leading", "tracking", "duration", "delay", "scale", "rotate", "translate-x", "translate-y", "basis", "order"}
    | {"columns", "aspect", "blur"}
)


def is_eligible(parsed: ParsedFile, languages: frozenset[str], *, skip_tests: bool = False) -> bool:
    if parsed.language not in languages or parsed.path.endswith(DECLARATION_SUFFIXES):
        return False
    return not (skip_tests and parsed.is_test)


def has_hook_token(parsed: ParsedFile) -> bool:
    return "use" in parsed.text and (not parsed.is_ascii or _USE_HOOK_RE.search(parsed.text) is not None)


def text_of(node: Node | None, parsed: ParsedFile | None = None) -> str:
    return (parsed.text_of(node) if parsed is not None else node_text(node)) or ""


def compact_of(parsed: ParsedFile, node: Node | None) -> str:
    text = parsed.text_of(node) or ""
    return "".join(text.split()) if (" " in text or "\n" in text or "\t" in text or "\r" in text) else text


def callee_text(parsed: ParsedFile, call: Node) -> str:
    return compact_of(parsed, call.child_by_field_name("function"))


def has_jsx(parsed: ParsedFile) -> bool:
    by = parsed.nodes_by_type
    return "jsx_element" in by or "jsx_self_closing_element" in by or "jsx_fragment" in by


def enclosing_body_function(node: Node) -> Node | None:
    child, holder = node, node.parent
    while holder is not None:
        if holder.type in FUNCTION_KINDS:
            return holder if holder.child_by_field_name("body") == child else None
        child, holder = holder, holder.parent
    return None


def _compute_jsx_owners(parsed: ParsedFile) -> frozenset[int]:
    by = parsed.nodes_by_type
    roots = (n for k in JSX_KINDS for n in by.get(k, ()) if n.parent is None or n.parent.type not in JSX_KINDS)
    return frozenset(fn.id for n in roots if (fn := enclosing_body_function(n)) is not None)


def jsx_owners(parsed: ParsedFile) -> frozenset[int]:
    return parsed.shared(frozenset, _compute_jsx_owners)


def _compute_jsx_openings(parsed: ParsedFile) -> tuple[Node, ...]:
    return tuple(parsed.nodes_of(*JSX_OPENING_KINDS))


def jsx_openings(parsed: ParsedFile) -> tuple[Node, ...]:
    return parsed.shared(tuple, _compute_jsx_openings)


def is_hook_name(name: str) -> bool:
    return len(name) > HOOK_PREFIX_LEN and name.startswith("use") and name[HOOK_PREFIX_LEN].isupper()


def unwrap_parens(node: Node | None) -> Node | None:
    while node is not None and node.type == "parenthesized_expression" and node.named_child_count:
        node = node.named_child(0)
    return node


def non_comment_children(node: Node) -> list[Node]:
    return [c for c in node.named_children if c.type != "comment"] if node.named_child_count else []


def _hoc_call_node(holder: Node, arg: Node, parsed: ParsedFile | None = None) -> Node | None:
    if holder.type != "arguments" or holder.parent is None or holder.parent.type != "call_expression":
        return None
    args = non_comment_children(holder)
    fn = holder.parent.child_by_field_name("function") if args and args[0] == arg else None
    callee = (compact_of(parsed, fn) if parsed is not None else "".join(text_of(fn).split())) if fn is not None else ""
    return holder.parent if callee in HOC_WRAPPERS else None


def unwrap_hoc_holder(node: Node, parsed: ParsedFile | None = None) -> Node | None:
    current, holder = node, node.parent
    while holder is not None:
        if holder.type == "parenthesized_expression":
            current, holder = holder, holder.parent
        elif (wrapped := _hoc_call_node(holder, current, parsed)) is not None:
            current, holder = wrapped, wrapped.parent
        else:
            return holder
    return None


def scope_role(parsed: ParsedFile, node: Node, *, require_jsx_for_named: bool) -> tuple[str | None, bool, bool]:
    is_named = node.type in {"function_declaration", "function_expression"}
    declared = (parsed.text_of(node.child_by_field_name("name")) or "") if is_named else ""
    holder = None if declared else unwrap_hoc_holder(node, parsed)
    target = holder.child_by_field_name("name") if holder is not None and holder.type == "variable_declarator" else None
    name = declared or ((parsed.text_of(target) or "") if target is not None and target.type == "identifier" else "")
    if name:
        is_hook = is_hook_name(name)
        is_pascal = name[0].isupper() and any(ch.islower() for ch in name)
        is_comp = is_pascal and (not require_jsx_for_named or node.id in jsx_owners(parsed))
        return (name if is_comp or is_hook else None), is_comp, is_hook
    if holder is not None and holder.type == "export_statement" and node.id in jsx_owners(parsed):
        return "<default export>", True, False
    return None, False, False


def assigned_call_names(parsed: ParsedFile, callees: frozenset[str], *, unwrap: bool = False) -> set[str]:
    names: set[str] = set()
    for decl in parsed.nodes_of("variable_declarator"):
        t, raw_v = decl.child_by_field_name("name"), decl.child_by_field_name("value")
        v = unwrap_parens(raw_v) if unwrap else raw_v
        if t is None or v is None or t.type != "identifier" or v.type != "call_expression":
            continue
        if callee_text(parsed, v) in callees and (name := parsed.text_of(t) or ""):
            names.add(name)
    return names


def tag_name(element: Node, parsed: ParsedFile | None = None) -> str:
    first = element.named_child(0) if element.named_child_count else None
    if first is not None and first.type != "comment":
        return text_of(first, parsed)
    return next((text_of(c, parsed) for c in element.named_children if c.type != "comment"), "")


def has_spread_props(element: Node) -> bool:
    return any(
        c.type == "jsx_expression" and any(i.type == "spread_element" for i in c.named_children)
        for c in element.named_children
    )


def _attr_entry(child: Node, parsed: ParsedFile | None) -> tuple[str, Node | None] | None:
    parts = non_comment_children(child)
    return (name, parts[1] if len(parts) > 1 else None) if parts and (name := text_of(parts[0], parsed)) else None


def jsx_attributes(element: Node, parsed: ParsedFile | None = None) -> dict[str, Node | None]:
    return dict(e for c in element.named_children if c.type == "jsx_attribute" and (e := _attr_entry(c, parsed)))


def jsx_attr(element: Node, attr_name: str, parsed: ParsedFile | None = None) -> Node | None:
    for c in element.named_children:
        if c.type == "jsx_attribute" and (e := _attr_entry(c, parsed)) is not None and e[0] == attr_name:
            return e[1]
    return None


def is_static_template(node: Node) -> bool:
    return not any(child.type == "template_substitution" for child in node.named_children)


def in_class_context(parsed: ParsedFile, node: Node, stop_kinds: frozenset[str]) -> bool:
    current, holder = node, node.parent
    while holder is not None:
        ht = holder.type
        if ht in stop_kinds or (
            ht == "binary_expression" and parsed.text_of(holder.child_by_field_name("operator")) in COMPARISON_OPS
        ):
            return False
        if ht == "ternary_expression" and current == holder.child_by_field_name("condition"):
            return False
        if ht == "jsx_attribute":
            return bool(holder.named_child_count) and parsed.text_of(holder.named_child(0)) == "className"
        if ht == "call_expression":
            return callee_text(parsed, holder).rsplit(".", 1)[-1] in CLASS_HELPER_NAMES
        current, holder = holder, holder.parent
    return False
