from collections.abc import Iterator
from pathlib import PurePath

lazy from tree_sitter import Node

from pristine.checks.boundaries.frontend.jsx_nodes import TAILWIND_PREFIXES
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
COMPARISON_OPS = frozenset({"==", "===", "!=", "!=="})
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


def _env_aliases(parsed: ParsedFile) -> set[str]:
    aliases = {"import.meta.env"}
    for decl in parsed.nodes_of("variable_declarator"):
        name_node = decl.child_by_field_name("name")
        value_node = decl.child_by_field_name("value")
        is_alias = (
            name_node is not None and name_node.type == "identifier" and node_text(value_node) == "import.meta.env"
        )
        if is_alias and (alias := node_text(name_node)) is not None:
            aliases.add(alias)
    return aliases


def _pattern_key(child: Node) -> str:
    if child.type == "pair_pattern":
        key_node = child.child_by_field_name("key")
        text = node_text(key_node) or ""
        return text.strip("\"'") if key_node is not None and key_node.type == "string" else text
    if child.type == "object_assignment_pattern":
        return node_text(child.child_by_field_name("left")) or ""
    return node_text(child) or ""


def _pattern_secret_findings(parsed: ParsedFile, pattern: Node) -> Iterator[Finding]:
    for child in pattern.named_children:
        prop = _pattern_key(child)
        if _is_secret_vite_name(prop):
            message = f"exposes secret-like Vite client env '{prop}' to the browser bundle; {VITE_FIX}"
            yield Finding(parsed.path, line_of(child), CHECK_ID, Severity.ERROR, message)


def _destructured_vite_findings(parsed: ParsedFile, env_aliases: set[str]) -> Iterator[Finding]:
    for decl in parsed.nodes_of("variable_declarator"):
        pattern = decl.child_by_field_name("name")
        value = decl.child_by_field_name("value")
        if pattern is not None and pattern.type == "object_pattern" and (node_text(value) or "") in env_aliases:
            yield from _pattern_secret_findings(parsed, pattern)


def _vite_secret_findings(parsed: ParsedFile) -> Iterator[Finding]:
    aliases = _env_aliases(parsed)
    for member in parsed.nodes_of("member_expression"):
        obj = node_text(member.child_by_field_name("object")) or ""
        prop = node_text(member.child_by_field_name("property")) or ""
        if obj in aliases and _is_secret_vite_name(prop):
            message = f"exposes secret-like Vite client env '{prop}' to the browser bundle; {VITE_FIX}"
            yield Finding(parsed.path, line_of(member), CHECK_ID, Severity.ERROR, message)
    for subscript in parsed.nodes_of("subscript_expression"):
        obj = node_text(subscript.child_by_field_name("object")) or ""
        index = subscript.child_by_field_name("index")
        prop = (node_text(index) or "").strip("\"'`") if index is not None and index.type == "string" else ""
        if obj in aliases and _is_secret_vite_name(prop):
            message = f"exposes secret-like Vite client env '{prop}' to the browser bundle; {VITE_FIX}"
            yield Finding(parsed.path, line_of(subscript), CHECK_ID, Severity.ERROR, message)
    yield from _destructured_vite_findings(parsed, aliases)


def _in_class_context(node: Node) -> bool:
    current, holder = node, node.parent
    while holder is not None:
        op = node_text(holder.child_by_field_name("operator")) if holder.type == "binary_expression" else None
        is_cond = holder.type == "ternary_expression" and current == holder.child_by_field_name("condition")
        if op in COMPARISON_OPS or is_cond or holder.type in {"statement_block", "program"}:
            return False
        if holder.type == "jsx_attribute":
            attr_name = node_text(holder.named_children[0]) if holder.named_children else ""
            return attr_name == "className"
        if holder.type == "call_expression":
            return callee_of(holder).rsplit(".", 1)[-1] in CLASS_HELPER_NAMES
        current, holder = holder, holder.parent
    return False


def _is_tailwind_utility_prefix(fragment: str) -> bool:
    if not fragment.endswith(("-", "-[")) or len(fragment) < MIN_PREFIX_LENGTH:
        return False
    parts = fragment.rsplit(maxsplit=1)
    token = parts[-1] if parts else ""
    utility = token.rsplit(":", 1)[-1].removeprefix("-").removesuffix("-[").removesuffix("-")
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
    findings: list[Finding] = []
    if "VITE_" in parsed.text:
        findings.extend(_vite_secret_findings(parsed))
    if "`" in parsed.text:
        findings.extend(_tailwind_findings(parsed))
    return findings


CHECK = FileCheck(
    check_id=CHECK_ID,
    title="Vite Client Secrets and Tailwind Dynamic Classes",
    summary=(
        "Vite import.meta.env.VITE_* reads (member, subscript, destructured, or aliased) naming secrets/tokens/keys "
        "in client code, and template-interpolated Tailwind utility prefixes or arbitrary values (such as "
        "`bg-${color}-500` or `bg-[${hex}]`) inside className or cn/clsx/twMerge/cva calls. Tests and .d.ts are exempt."
    ),
    run=requiring(mentions_any(REQUIRED_TEXT), check_vite_tailwind),
)
