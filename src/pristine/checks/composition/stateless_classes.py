import re

lazy from tree_sitter import Node

from pristine.checks.composition.concrete_inheritance import (
    ALL_SCRIPT_CLASSES,
    base_name,
    body_children,
    module_classes,
    plain_header,
)
from pristine.checks.definitions import FileCheck
from pristine.reports.findings import Finding, Severity
from pristine.services.grammars import SCRIPT_LANGUAGES
from pristine.syntax.parsing import ParsedFile, all_nodes, is_docstring, line_of, node_text, typed_nodes

CHECK_ID = "DEP-2"
SCRIPT_LANGUAGE_SET = frozenset(SCRIPT_LANGUAGES)
PLAIN_BASES = frozenset({"object"})
METHOD_DECORATORS = frozenset({"staticmethod", "classmethod"})
METHOD_KIND = "function_definition"
NEUTRAL_MEMBER_KINDS = frozenset(["pass_statement", "comment"])
STUB_STATEMENT_KINDS = frozenset(["pass_statement", "raise_statement", "comment", "ellipsis"])
SCRIPT_WRITE_KINDS = frozenset(
    ["assignment_expression", "augmented_assignment_expression", "update_expression", "unary_expression"]
)
DUNDER_NAME = re.compile(r"__\w+__")
TEST_CLASS_NAME = re.compile(r"Test\w*")
MESSAGE = "class '{name}' only groups functions that need no instance; make them module-level functions"


def _py_extended_bases(parsed: ParsedFile) -> set[str]:
    holders = (node.child_by_field_name("superclasses") for node in typed_nodes(parsed, "class_definition"))
    return {(node_text(b) or "").rsplit(".", 1)[-1] for h in holders if h is not None for b in h.named_children}


def _py_free_method(method: Node, decorators: set[str | None]) -> bool:
    body = method.child_by_field_name("body")
    if DUNDER_NAME.fullmatch(node_text(method.child_by_field_name("name")) or "") or body is None:
        return False
    if all(stmt.type in STUB_STATEMENT_KINDS or is_docstring(stmt) for stmt in body.named_children):
        return False
    if "staticmethod" in decorators:
        return True
    params = method.child_by_field_name("parameters")
    first = params.named_children[0] if params is not None and params.named_children else None
    if first is not None and first.type == "typed_parameter":
        first = first.named_children[0]
    receiver = node_text(first) if first is not None and first.type == "identifier" else None
    return (
        "classmethod" in decorators
        and receiver is not None
        and not any(node.type == "identifier" and node_text(node) == receiver for node in all_nodes(body))
    )


def _py_free_member(member: Node) -> bool:
    if member.type == METHOD_KIND:
        return _py_free_method(member, set())
    if member.type == "decorated_definition":
        method = member.child_by_field_name("definition")
        decs = {node_text(c.named_children[0]) for c in member.named_children if c.type == "decorator"}
        return (
            method is not None
            and method.type == METHOD_KIND
            and decs <= METHOD_DECORATORS
            and _py_free_method(method, decs)
        )
    return member.type in NEUTRAL_MEMBER_KINDS or is_docstring(member)


def _py_is_stateless(node: Node) -> bool:
    bases = node.child_by_field_name("superclasses")
    if node.child_by_field_name("type_parameters") is not None:
        return False
    if bases is not None and not ({node_text(base) for base in bases.named_children} <= PLAIN_BASES):
        return False
    body = node.child_by_field_name("body")
    members = [] if body is None else body.named_children
    names = [
        node_text(m.child_by_field_name("name")) or ""
        for member in members
        if (m := member.child_by_field_name("definition") or member).type == METHOD_KIND
    ]
    public = [name for name in names if not name.startswith("_")]
    return (len(public) < len(names) or (len(public) <= 1 and bool(names))) and all(_py_free_member(m) for m in members)


def _py_used_as_namespace(root: Node, node: Node, name: str) -> bool:
    outside = [
        found
        for child in root.named_children
        if child != node and not (node_text(child) or "").startswith("__all__")
        for found in all_nodes(child)
    ]
    if any(found.type == "string" and name in (node_text(found) or "") for found in outside):
        return False
    return all(
        (h := found.parent) is not None and h.type == "attribute" and h.child_by_field_name("object") == found
        for found in outside
        if found.type == "identifier" and node_text(found) == name
    )


def _python_stateless(parsed: ParsedFile) -> list[Finding]:
    in_tests = parsed.is_test
    extended: set[str] | None = None
    findings: list[Finding] = []
    for node in parsed.root.named_children:
        if node.type != "class_definition":
            continue
        name = parsed.text_of(node.child_by_field_name("name")) or ""
        if (in_tests and TEST_CLASS_NAME.fullmatch(name) is not None) or not _py_is_stateless(node):
            continue
        if extended is None:
            extended = _py_extended_bases(parsed)
        if name not in extended and _py_used_as_namespace(parsed.root, node, name):
            findings.append(Finding(parsed.path, line_of(node), CHECK_ID, Severity.WARNING, MESSAGE.format(name=name)))
    return findings


def _js_static_method(node: Node) -> bool:
    name = node.child_by_field_name("name")
    return (
        node.type == "method_definition"
        and any(child.type == "static" for child in node.children)
        and not any(child.type in {"decorator", "get", "set"} for child in node.children)
        and name is not None
        and name.type in {"property_identifier", "private_property_identifier"}
        and bool(body_children(node))
        and not any(child.type in {"this", "super"} for child in all_nodes(node))
    )


def _js_is_public(method: Node) -> bool:
    name = node_text(method.child_by_field_name("name")) or ""
    return not name.startswith(("_", "#")) and not any(
        node_text(child) in {"private", "protected"} for child in method.named_children
    )


def _js_namespace_only(parsed: ParsedFile, node: Node, name: str) -> bool:
    if any(name in (node_text(found) or "") for found in parsed.nodes_of("string")):
        return False
    declaration = node.child_by_field_name("name")
    return all(
        (p := found.parent) is not None
        and p.type == "member_expression"
        and p.child_by_field_name("object") == found
        and (p.parent is None or p.parent.type not in SCRIPT_WRITE_KINDS)
        for found in parsed.nodes_of("identifier", "type_identifier")
        if found != declaration and node_text(found) == name
    )


def _script_stateless(parsed: ParsedFile) -> list[Finding]:
    candidates = [
        (name, node)
        for name, node in module_classes(parsed).items()
        if plain_header(node)
        and (methods := body_children(node))
        and all(_js_static_method(m) for m in methods)
        and sum(map(_js_is_public, methods)) == 1
    ]
    if not candidates:
        return []
    extended = {base_name(node) for node in parsed.nodes_of(*ALL_SCRIPT_CLASSES)}
    return [
        Finding(parsed.path, line_of(node), CHECK_ID, Severity.WARNING, MESSAGE.format(name=name))
        for name, node in candidates
        if name not in extended and _js_namespace_only(parsed, node, name)
    ]


def check_stateless_classes(parsed: ParsedFile) -> list[Finding]:
    if parsed.language == "python":
        has_candidate = "class " in parsed.text and ("staticmethod" in parsed.text or "classmethod" in parsed.text)
        return _python_stateless(parsed) if has_candidate else []
    if parsed.language in SCRIPT_LANGUAGE_SET and not parsed.is_test:
        return _script_stateless(parsed) if "class " in parsed.text and "static" in parsed.text else []
    return []


CHECK = FileCheck(
    check_id=CHECK_ID,
    title="Stateless Classes",
    summary=(
        "Python module-level classes that only group static or class methods, with one public method or "
        "private helpers, no bases, decorators, attributes, or instances. "
        "JS/TS: plain classes with one public static operation and optional private helpers, "
        "no state, this/super use, inheritance, decorators, or non-namespace references in their module."
    ),
    run=check_stateless_classes,
)
