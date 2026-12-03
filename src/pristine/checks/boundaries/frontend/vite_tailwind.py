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

CHECK_ID = "SAFE-26"
MIN_PREFIX_LENGTH = 2
DECLARATION_SUFFIXES = (".d.ts", ".d.mts", ".d.cts")
SECRET_MARKERS = ("SECRET", "PRIVATE", "PASSWORD", "PASSWD", "API_KEY", "ACCESS_KEY", "TOKEN", "CREDENTIAL", "AUTH_KEY")
PUBLIC_MARKERS = ("PUBLIC", "PUBLISHABLE")
CLASS_HELPER_NAMES = frozenset({"cn", "clsx", "classNames", "classnames", "twMerge", "twJoin", "cva"})
TAILWIND_PREFIXES = frozenset(
    {
        "bg",
        "text",
        "border",
        "ring",
        "outline",
        "divide",
        "from",
        "via",
        "to",
        "fill",
        "stroke",
        "accent",
        "caret",
        "decoration",
        "shadow",
        "p",
        "px",
        "py",
        "pt",
        "pr",
        "pb",
        "pl",
        "ps",
        "pe",
        "m",
        "mx",
        "my",
        "mt",
        "mr",
        "mb",
        "ml",
        "ms",
        "me",
        "gap",
        "gap-x",
        "gap-y",
        "space-x",
        "space-y",
        "w",
        "h",
        "size",
        "min-w",
        "max-w",
        "min-h",
        "max-h",
        "top",
        "right",
        "bottom",
        "left",
        "inset",
        "inset-x",
        "inset-y",
        "z",
        "grid-cols",
        "grid-rows",
        "col-span",
        "row-span",
        "rounded",
        "rounded-t",
        "rounded-b",
        "rounded-l",
        "rounded-r",
        "opacity",
        "font",
        "leading",
        "tracking",
        "duration",
        "delay",
        "scale",
        "rotate",
        "translate-x",
        "translate-y",
        "basis",
        "order",
        "columns",
        "aspect",
        "blur",
    }
)
REQUIRED_TEXT = dict.fromkeys(SCRIPT_LANGUAGES, ("VITE_", "`"))
VITE_FIX = "remove secrets from VITE_* client env vars and keep them on the backend"
TAILWIND_FIX = "map dynamic variants to complete static Tailwind class strings instead of interpolating prefixes"


def _is_secret_vite_name(name: str) -> bool:
    if not name.startswith("VITE_"):
        return False
    upper = name.upper()
    if any(marker in upper for marker in PUBLIC_MARKERS):
        return False
    return any(marker in upper for marker in SECRET_MARKERS)


def _vite_secret_findings(parsed: ParsedFile) -> Iterator[Finding]:
    for member in parsed.nodes_of("member_expression"):
        obj = node_text(member.child_by_field_name("object")) or ""
        prop = node_text(member.child_by_field_name("property")) or ""
        if obj == "import.meta.env" and _is_secret_vite_name(prop):
            message = f"exposes secret-like Vite client env '{prop}' to the browser bundle; {VITE_FIX}"
            yield Finding(parsed.path, line_of(member), CHECK_ID, Severity.ERROR, message)


def _in_class_context(node: Node) -> bool:
    holder = node.parent
    while holder is not None:
        if holder.type == "jsx_attribute":
            attr_name = node_text(holder.named_children[0]) if holder.named_children else ""
            return attr_name == "className"
        if holder.type == "call_expression":
            return callee_of(holder).rsplit(".", 1)[-1] in CLASS_HELPER_NAMES
        if holder.type in {"statement_block", "program"}:
            return False
        holder = holder.parent
    return False


def _is_tailwind_utility_prefix(fragment: str) -> bool:
    if not fragment.endswith("-") or len(fragment) < MIN_PREFIX_LENGTH:
        return False
    parts = fragment.rsplit(maxsplit=1)
    token = parts[-1] if parts else ""
    utility = token.rsplit(":", 1)[-1].removeprefix("-").removesuffix("-")
    return utility in TAILWIND_PREFIXES


def _has_interpolated_utility_prefix(template: Node) -> bool:
    children = template.named_children
    for index, child in enumerate(children):
        if child.type != "template_substitution" or index == 0:
            continue
        previous = children[index - 1]
        if previous.type == "string_fragment" and _is_tailwind_utility_prefix(node_text(previous) or ""):
            return True
    return False


def _tailwind_findings(parsed: ParsedFile) -> Iterator[Finding]:
    for template in parsed.nodes_of("template_string"):
        if _in_class_context(template) and _has_interpolated_utility_prefix(template):
            message = f"dynamic Tailwind class fragment in '{node_text(template)}'; {TAILWIND_FIX}"
            yield Finding(parsed.path, line_of(template), CHECK_ID, Severity.ERROR, message)


def check_vite_tailwind(parsed: ParsedFile) -> list[Finding]:
    if (
        parsed.language not in SCRIPT_LANGUAGES
        or parsed.path.endswith(DECLARATION_SUFFIXES)
        or is_test_path(PurePath(parsed.path))
    ):
        return []
    return [*_vite_secret_findings(parsed), *_tailwind_findings(parsed)]


CHECK = FileCheck(
    check_id=CHECK_ID,
    title="Vite Client Secrets and Tailwind Dynamic Classes",
    summary=(
        "Vite import.meta.env.VITE_* reads naming secrets/tokens/keys in client code, and template-interpolated "
        "Tailwind utility prefixes (such as `bg-${color}-500`) inside className or cn/clsx/twMerge/cva calls. "
        "Tests and declaration files are exempt."
    ),
    run=requiring(mentions_any(REQUIRED_TEXT), check_vite_tailwind),
)
