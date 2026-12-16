lazy from tree_sitter import Node

from pristine.checks.definitions import FileCheck
from pristine.checks.prefilters import requiring
from pristine.reports.findings import Finding, Severity
from pristine.syntax.parsing import ParsedFile, line_of

CHECK_ID = "STR-27"
PYTHON_LANGUAGE = "python"
DUNDER_ALL = "__all__"
DICT_ATTR = "__dict__"
STRING_CHILD_COUNT = 3
MIN_ATTR_MUTATION_ARGS = 2
ATTR_NAME_ARG_INDEX = 1
MESSAGE = (
    "Python __all__ is banned; import directly from the owning module and use a leading underscore for private names"
)
SUMMARY = (
    "Python __all__ definitions, mutations, deletions, and imports. "
    "Import directly from the owning module and use a leading underscore for private names."
)
CONTAINER_TARGET_KINDS = frozenset(
    {"pattern_list", "tuple_pattern", "list_pattern", "list_splat_pattern", "parenthesized_expression"}
)
NAMESPACE_CALLS = frozenset({"globals", "locals", "vars"})
ATTR_MUTATION_CALLS = frozenset({"setattr", "delattr"})
MUTATING_LIST_METHODS = frozenset({"append", "extend", "insert", "remove", "pop", "clear", "sort", "reverse"})
DICT_MUTATION_METHODS = frozenset({"setdefault"})


def _mentions_dunder_all(parsed: ParsedFile) -> bool:
    return parsed.language == PYTHON_LANGUAGE and DUNDER_ALL in parsed.text


def _is_dunder_all_string(parsed: ParsedFile, node: Node | None) -> bool:
    if node is None or node.type != "string" or node.child_count != STRING_CHILD_COUNT:
        return False
    p0, p1, p2 = node.child(0), node.child(1), node.child(2)
    if (p0.type, p1.type, p2.type) != ("string_start", "string_content", "string_end"):
        return False
    return parsed.text_of(p1) == DUNDER_ALL


def _is_namespace_dict(parsed: ParsedFile, node: Node | None) -> bool:
    if node is None:
        return False
    if node.type == "call":
        fn = node.child_by_field_name("function")
        return fn is not None and fn.type == "identifier" and parsed.text_of(fn) in NAMESPACE_CALLS
    if node.type == "attribute":
        return parsed.text_of(node.child_by_field_name("attribute")) == DICT_ATTR
    return False


def _writes_dunder_all(parsed: ParsedFile, target: Node | None) -> bool:
    if target is None:
        return False
    kind = target.type
    if kind == "identifier":
        return parsed.text_of(target) == DUNDER_ALL
    if kind == "attribute":
        return parsed.text_of(target.child_by_field_name("attribute")) == DUNDER_ALL
    if kind == "subscript":
        value = target.child_by_field_name("value")
        return _writes_dunder_all(parsed, value) or (
            _is_namespace_dict(parsed, value) and _is_dunder_all_string(parsed, target.child_by_field_name("subscript"))
        )
    if kind in CONTAINER_TARGET_KINDS:
        return any(_writes_dunder_all(parsed, child) for child in target.named_children)
    return False


def _positional_args(call: Node) -> list[Node]:
    args = call.child_by_field_name("arguments")
    if args is None:
        return []
    return [arg for arg in args.named_children if arg.type != "keyword_argument"]


def _is_dunder_all_mutation_call(parsed: ParsedFile, call: Node) -> bool:
    fn = call.child_by_field_name("function")
    if fn is None:
        return False
    if fn.type == "attribute":
        obj, attr = fn.child_by_field_name("object"), parsed.text_of(fn.child_by_field_name("attribute"))
        if attr in MUTATING_LIST_METHODS and _writes_dunder_all(parsed, obj):
            return True
        if attr in DICT_MUTATION_METHODS and _is_namespace_dict(parsed, obj):
            pos = _positional_args(call)
            return bool(pos) and _is_dunder_all_string(parsed, pos[0])
        return False
    if fn.type == "identifier" and parsed.text_of(fn) in ATTR_MUTATION_CALLS:
        pos = _positional_args(call)
        return len(pos) >= MIN_ATTR_MUTATION_ARGS and _is_dunder_all_string(parsed, pos[ATTR_NAME_ARG_INDEX])
    return False


def _binds_dunder_all_import(parsed: ParsedFile, stmt: Node) -> bool:
    for imp in stmt.children_by_field_name("name"):
        bound = imp.child_by_field_name("alias") if imp.type == "aliased_import" else imp
        if parsed.text_of(bound) == DUNDER_ALL:
            return True
    return False


def _deletes_dunder_all(parsed: ParsedFile, stmt: Node) -> bool:
    return any(_writes_dunder_all(parsed, child) for child in stmt.named_children)


def check_banned_dunder_all(parsed: ParsedFile) -> list[Finding]:
    matches: list[Node] = []
    for node in parsed.nodes_of("assignment", "augmented_assignment"):
        if _writes_dunder_all(parsed, node.child_by_field_name("left")):
            matches.append(node)
    for node in parsed.nodes_of("named_expression"):
        if parsed.text_of(node.child_by_field_name("name")) == DUNDER_ALL:
            matches.append(node)
    for node in parsed.nodes_of("delete_statement"):
        if _deletes_dunder_all(parsed, node):
            matches.append(node)
    for node in parsed.nodes_of("import_from_statement"):
        if _binds_dunder_all_import(parsed, node):
            matches.append(node)
    for node in parsed.nodes_of("call"):
        if _is_dunder_all_mutation_call(parsed, node):
            matches.append(node)
    matches.sort(key=lambda item: (item.start_byte, item.end_byte))
    return [Finding(parsed.path, line_of(node), CHECK_ID, Severity.ERROR, MESSAGE) for node in matches]


CHECK = FileCheck(
    check_id=CHECK_ID,
    title="Banned Python __all__",
    summary=SUMMARY,
    run=requiring(_mentions_dunder_all, check_banned_dunder_all),
)
