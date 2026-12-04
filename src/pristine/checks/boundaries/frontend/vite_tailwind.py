from collections.abc import Iterator

lazy from tree_sitter import Node

from pristine.checks.boundaries.frontend import jsx_nodes as jn
from pristine.checks.definitions import FileCheck
from pristine.reports.findings import Finding, Severity
from pristine.syntax.parsing import ParsedFile, line_of

CHECK_ID = "SAFE-26"
MIN_PREFIX_LENGTH = 2
SECRET_MARKERS = ("SECRET", "PRIVATE", "PASSWORD", "PASSWD", "API_KEY", "ACCESS_KEY", "TOKEN", "CREDENTIAL", "AUTH_KEY")
PUBLIC_MARKERS = ("PUBLIC", "PUBLISHABLE")
CLASS_CONTEXT_STOPS = frozenset({"statement_block", "program"})
CLASS_TOKENS = ("className", *jn.CLASS_HELPER_NAMES)
VITE_FIX = "remove secrets from VITE_* client env vars and keep them on the backend"
TAILWIND_FIX = "map dynamic variants to complete static Tailwind class strings instead of interpolating prefixes"


def _is_secret_vite_name(name: str) -> bool:
    if not name.startswith("VITE_"):
        return False
    upper = name.upper()
    return not any(m in upper for m in PUBLIC_MARKERS) and any(m in upper for m in SECRET_MARKERS)


def _env_aliases(parsed: ParsedFile) -> set[str]:
    aliases = {"import.meta.env"}
    for decl in parsed.nodes_of("variable_declarator"):
        name_node = decl.child_by_field_name("name")
        value_node = decl.child_by_field_name("value")
        if (
            name_node is not None
            and name_node.type == "identifier"
            and parsed.text_of(value_node) == "import.meta.env"
            and (alias := parsed.text_of(name_node)) is not None
        ):
            aliases.add(alias)
    return aliases


def _pattern_key(parsed: ParsedFile, child: Node) -> str:
    if child.type == "pair_pattern":
        key_node = child.child_by_field_name("key")
        text = parsed.text_of(key_node) or ""
        return text.strip("\"'") if key_node is not None and key_node.type == "string" else text
    if child.type == "object_assignment_pattern":
        return parsed.text_of(child.child_by_field_name("left")) or ""
    return parsed.text_of(child) or ""


def _vite_finding(path: str, node: Node, prop: str) -> Finding:
    msg = f"exposes secret-like Vite client env '{prop}' to the browser bundle; {VITE_FIX}"
    return Finding(path, line_of(node), CHECK_ID, Severity.ERROR, msg)


def _pattern_secret_findings(parsed: ParsedFile, pattern: Node) -> Iterator[Finding]:
    for child in pattern.named_children:
        if _is_secret_vite_name(prop := _pattern_key(parsed, child)):
            yield _vite_finding(parsed.path, child, prop)


def _vite_secret_findings(parsed: ParsedFile) -> Iterator[Finding]:
    aliases = _env_aliases(parsed)
    for member in parsed.nodes_of("member_expression"):
        prop = parsed.text_of(member.child_by_field_name("property")) or ""
        if _is_secret_vite_name(prop) and (parsed.text_of(member.child_by_field_name("object")) or "") in aliases:
            yield _vite_finding(parsed.path, member, prop)
    for subscript in parsed.nodes_of("subscript_expression"):
        index = subscript.child_by_field_name("index")
        prop = (parsed.text_of(index) or "").strip("\"'`") if index is not None and index.type == "string" else ""
        if _is_secret_vite_name(prop) and (parsed.text_of(subscript.child_by_field_name("object")) or "") in aliases:
            yield _vite_finding(parsed.path, subscript, prop)
    for decl in parsed.nodes_of("variable_declarator"):
        pattern, value = decl.child_by_field_name("name"), decl.child_by_field_name("value")
        if pattern is not None and pattern.type == "object_pattern" and (parsed.text_of(value) or "") in aliases:
            yield from _pattern_secret_findings(parsed, pattern)


def _is_tailwind_utility_prefix(fragment: str) -> bool:
    if not fragment.endswith(("-", "-[")) or len(fragment) < MIN_PREFIX_LENGTH:
        return False
    parts = fragment.rsplit(maxsplit=1)
    token = parts[-1] if parts else ""
    utility = token.rsplit(":", 1)[-1].removeprefix("-").removesuffix("-[").removesuffix("-")
    return utility in jn.TAILWIND_PREFIXES


def _has_interpolated_utility_prefix(parsed: ParsedFile, template: Node) -> bool:
    children = template.named_children
    for index, child in enumerate(children):
        if child.type != "template_substitution" or index == 0:
            continue
        previous = children[index - 1]
        if previous.type == "string_fragment" and _is_tailwind_utility_prefix(parsed.text_of(previous) or ""):
            return True
    return False


def _tailwind_findings(parsed: ParsedFile) -> Iterator[Finding]:
    for template in parsed.nodes_of("template_string"):
        if _has_interpolated_utility_prefix(parsed, template) and jn.in_class_context(
            parsed, template, CLASS_CONTEXT_STOPS
        ):
            msg = f"dynamic Tailwind class fragment in '{parsed.text_of(template)}'; {TAILWIND_FIX}"
            yield Finding(parsed.path, line_of(template), CHECK_ID, Severity.ERROR, msg)


def check_vite_tailwind(parsed: ParsedFile) -> list[Finding]:
    if not jn.is_eligible(parsed, jn.SCRIPT_LANGUAGES_SET, skip_tests=True):
        return []
    text = parsed.text
    findings: list[Finding] = []
    if "VITE_" in text and "import.meta.env" in text:
        findings.extend(_vite_secret_findings(parsed))
    if "`" in text and "${" in text and any(token in text for token in CLASS_TOKENS):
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
    run=check_vite_tailwind,
)
