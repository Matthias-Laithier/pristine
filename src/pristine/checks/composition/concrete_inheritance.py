import re
from collections import Counter
from collections.abc import Callable

lazy from tree_sitter import Node

from pristine.checks.definitions import FileCheck
from pristine.reports.findings import Finding, Severity
from pristine.services.grammars import SCRIPT_LANGUAGES
from pristine.syntax.parsing import ParsedFile, all_nodes, is_docstring, line_of, node_text, unwrapped
from pristine.syntax.python_scopes import CLASS_KIND, FUNCTION_KIND

CHECK_ID = "DEP-1"
SCRIPT_LANGUAGE_SET = frozenset(SCRIPT_LANGUAGES)
PLAIN_BASES = frozenset({"object"})
EXTENSION_NAME = re.compile(r"_|.*(Base|Mixin|Abstract|Interface|Protocol|Default)")
DUNDER_NAME = re.compile(r"__\w+__")
STUB_KINDS = frozenset(["pass_statement", "ellipsis", "raise_statement"])
EMPTY_VALUES = frozenset(["none", "list", "dictionary", "tuple", "true", "false", "string", "integer"])
CONSTANT_KINDS = frozenset(["null", "true", "false", "number", "string", "array", "object"])
SCRIPT_CLASS_KINDS = frozenset(("class_declaration", "abstract_class_declaration"))
ALL_SCRIPT_CLASSES = ("class_declaration", "class", "abstract_class_declaration")
EXCLUDED_METHOD_MODS = frozenset(["static", "get", "set", "decorator", "accessibility_modifier", "abstract"])
ABSTRACT_MEMBERS = frozenset(["abstract_method_signature", "method_signature", "decorator"])
THROW_KINDS = frozenset({"throw_statement"})
MIN_BEHAVIOR_STATEMENTS = 2
MIN_CLASSES = 2
MESSAGE = (
    "class '{name}' subclasses concrete '{base}' and overrides '{method}'; "
    "wrap the base in a new class that delegates to it"
)


def module_classes(parsed: ParsedFile, kinds: frozenset[str] = SCRIPT_CLASS_KINDS) -> dict[str, Node]:
    return {
        node_text(node.child_by_field_name("name")) or "": node
        for node in map(unwrapped, parsed.root.named_children)
        if node.type in kinds
    }


def base_name(node: Node) -> str | None:
    holder = next((child for child in node.named_children if child.type == "class_heritage"), None)
    if holder is None:
        return None
    clauses = [child for child in holder.named_children if child.type in {"extends_clause", "identifier"}]
    if len(clauses) != 1:
        return None
    clause = clauses[0]
    if clause.type == "identifier":
        return node_text(clause)
    value = clause.child_by_field_name("value")
    return node_text(value) if value is not None and value.type == "identifier" else None


def body_children(node: Node) -> list[Node]:
    body = node.child_by_field_name("body")
    return [] if body is None else [child for child in body.named_children if child.type != "comment"]


def plain_header(node: Node) -> bool:
    return (
        node.type == "class_declaration"
        and not any(child.type in {"class_heritage", "decorator"} for child in node.named_children)
        and node.child_by_field_name("type_parameters") is None
        and not (node.parent is not None and any(child.type == "decorator" for child in node.parent.named_children))
    )


def _is_stub(
    body: list[Node], stub_kinds: frozenset[str], empty_values: frozenset[str], *, allow_bare: bool = False
) -> bool:
    if len(body) != 1:
        return not body
    stmt = body[0]
    inner = stmt.named_children[0] if stmt.named_children else None
    is_const_ret = stmt.type == "return_statement" and (inner is None or inner.type in empty_values)
    is_bare = allow_bare and stmt.type == "expression_statement" and inner is not None and inner.type in stub_kinds
    return stmt.type in stub_kinds or is_const_ret or is_bare


def _py_bases(node: Node) -> list[str]:
    bases = node.child_by_field_name("superclasses")
    return [] if bases is None else [node_text(base) or "" for base in bases.named_children]


def _py_methods(node: Node) -> dict[str, Node]:
    body = node.child_by_field_name("body")
    if body is None:
        return {}
    named = {node_text(m.child_by_field_name("name")) or "": m for m in map(unwrapped, body.named_children)}
    return {name: m for name, m in named.items() if m.type == FUNCTION_KIND and not DUNDER_NAME.fullmatch(name)}


def _py_statements(method: Node) -> list[Node]:
    body = method.child_by_field_name("body")
    return [] if body is None else [node for node in body.named_children if not is_docstring(node)]


def _py_concrete(node: Node, name: str) -> bool:
    if not (set(_py_bases(node)) <= PLAIN_BASES and node.child_by_field_name("type_parameters") is None):
        return False
    if EXTENSION_NAME.match(name) is not None or (
        node.parent is not None and node.parent.type == "decorated_definition"
    ):
        return False
    if any("abstractmethod" in (node_text(d) or "") for d in all_nodes(node) if d.type == "decorator"):
        return False
    return not any(
        _is_stub(_py_statements(m), STUB_KINDS, EMPTY_VALUES, allow_bare=True) for m in _py_methods(node).values()
    )


def _js_methods(node: Node) -> dict[str, Node]:
    return {
        node_text(name) or "": member
        for member in body_children(node)
        if member.type == "method_definition"
        and (name := member.child_by_field_name("name")) is not None
        and name.type == "property_identifier"
        and node_text(name) != "constructor"
        and not any(child.type in EXCLUDED_METHOD_MODS for child in member.children)
    }


def _js_concrete(node: Node, name: str) -> bool:
    if not plain_header(node) or EXTENSION_NAME.match(name) is not None:
        return False
    if any(c.type == "decorator" for c in all_nodes(node)) or any(
        m.type in ABSTRACT_MEMBERS for m in body_children(node)
    ):
        return False
    return not any(_is_stub(body_children(m), THROW_KINDS, CONSTANT_KINDS) for m in _js_methods(node).values())


def _report_overrides(
    parsed: ParsedFile,
    classes: dict[str, Node],
    candidates: list[tuple[str, Node, str]],
    counts: Counter[str],
    is_concrete: Callable[[Node, str], bool],
    get_methods: Callable[[Node], dict[str, Node]],
    get_statements: Callable[[Node], list[Node]],
) -> list[Finding]:
    findings: list[Finding] = []
    for name, node, base in candidates:
        if counts[base] != 1 or not is_concrete(classes[base], base):
            continue
        inherited = get_methods(classes[base])
        replaced = sorted(get_methods(node).keys() & inherited.keys())
        method = next((key for key in replaced if len(get_statements(inherited[key])) >= MIN_BEHAVIOR_STATEMENTS), None)
        if method is not None:
            message = MESSAGE.format(name=name, base=base, method=method)
            findings.append(Finding(parsed.path, line_of(node), CHECK_ID, Severity.WARNING, message))
    return findings


def _python_overrides(parsed: ParsedFile) -> list[Finding]:
    classes = module_classes(parsed, frozenset({CLASS_KIND}))
    if len(classes) < MIN_CLASSES:
        return []
    bases_by_class = {name: _py_bases(node) for name, node in classes.items()}
    counts = Counter(base for bases in bases_by_class.values() for base in bases)
    candidates = [(n, classes[n], b[0]) for n, b in bases_by_class.items() if len(b) == 1 and b[0] in classes]
    return _report_overrides(parsed, classes, candidates, counts, _py_concrete, _py_methods, _py_statements)


def _script_overrides(parsed: ParsedFile) -> list[Finding]:
    classes = module_classes(parsed)
    if len(classes) < MIN_CLASSES:
        return []
    candidates = [(n, node, b) for n, node in classes.items() if (b := base_name(node)) is not None and b in classes]
    if not candidates:
        return []
    counts = Counter(b for node in parsed.nodes_of(*ALL_SCRIPT_CLASSES) if (b := base_name(node)) is not None)
    return _report_overrides(parsed, classes, candidates, counts, _js_concrete, _js_methods, body_children)


def check_concrete_inheritance(parsed: ParsedFile) -> list[Finding]:
    if parsed.is_test:
        return []
    if parsed.language == "python":
        return _python_overrides(parsed) if "class " in parsed.text else []
    if parsed.language in SCRIPT_LANGUAGE_SET and "extends" in parsed.text:
        return _script_overrides(parsed)
    return []


CHECK = FileCheck(
    check_id=CHECK_ID,
    title="Concrete Inheritance Overrides",
    summary=(
        "Python classes outside tests whose only base is a plain concrete class of the same module, one with no "
        "bases, decorators, abstract or stub methods, extension name, or other subclass there, and that override "
        "one of its methods that holds at least two statements. "
        "JS/TS: the same single-variant override heuristic for plain same-module classes."
    ),
    run=check_concrete_inheritance,
)
