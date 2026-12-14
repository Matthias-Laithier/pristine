import re
from collections.abc import Iterator

lazy from tree_sitter import Node

from pristine.checks.definitions import FileCheck
from pristine.checks.prefilters import requiring
from pristine.reports.findings import Finding, Severity
from pristine.services.grammars import SCRIPT_LANGUAGES
from pristine.syntax.calls import callee_of
from pristine.syntax.parsing import ParsedFile, is_docstring, line_of, node_text

CHECK_ID = "STR-24"
SCRIPT_LANGUAGE_SET = frozenset(SCRIPT_LANGUAGES)
EXEMPT_DECORATORS = frozenset({"abstractmethod", "overload"})
EXEMPT_BASE_SUFFIXES = ("Protocol", "ABC", "ABCMeta", "Exception", "Error", "Warning", "TypedDict", "Enum")
EXEMPT_DUNDERS = frozenset({"__enter__", "__exit__", "__aenter__", "__aexit__", "__del__", "__post_init__"})
FIXTURE_PATH_RE = re.compile(
    r"(?:^|[/_.-])(?:fixture|fixtures|fake|fakes|mock|mocks|test[_-]context|testing)(?:$|[/_.-])", re.IGNORECASE
)
SCRIPT_FN_KINDS = ("function_declaration", "method_definition", "arrow_function", "function_expression")
PLACEHOLDER_TEXT = re.compile(
    r"^\s*(?:todo|fixme|tbd|placeholder|not implemented|unimplemented|stub)(?:[:!\s].*)?$", re.IGNORECASE
)
THROW_STUB_TEXT = re.compile(r"\b(?:not implemented|unimplemented|todo|fixme|stub)\b", re.IGNORECASE)
NOT_IMPL_MSG = (
    "unimplemented production stub 'raise NotImplementedError'; implement the behavior or mark the interface "
    "as @abstractmethod / Protocol"
)
MIN_QUOTED_LEN, MIN_TRIPLE_QUOTED_LEN = 2, 6
EMPTY_STUB_MSG = "placeholder stub body ('{}') in production function '{}'; implement it or remove the dead stub"
PLACEHOLDER_RETURN_MSG = (
    "production function returns placeholder string {}; implement the real logic instead of shipping a stub"
)
SCRIPT_THROW_MSG = "unimplemented production stub throws '{}'; implement the behavior instead of shipping a placeholder"


def _strip_quotes(raw: str) -> str | None:
    if len(raw) >= MIN_TRIPLE_QUOTED_LEN and raw[:3] == raw[-3:] and raw[:3] in {'"""', "'''"}:
        return raw[3:-3]
    if len(raw) >= MIN_QUOTED_LEN and raw[0] == raw[-1] and raw[0] in {"'", '"', "`"}:
        return raw[1:-1]
    return None


def _has_exempt_decorator(parent: Node | None) -> bool:
    if parent is None or parent.type != "decorated_definition":
        return False
    for child in parent.named_children:
        if child.type != "decorator" or not child.named_child_count:
            continue
        raw = node_text(child.named_child(0)) or ""
        if raw.split("(", 1)[0].rsplit(".", 1)[-1] in EXEMPT_DECORATORS:
            return True
    return False


def _has_exempt_base(cls_node: Node) -> bool:
    bases = node_text(cls_node.child_by_field_name("superclasses")) or ""
    return any(suffix in bases for suffix in EXEMPT_BASE_SUFFIXES)


def _enclosing_class_is_exempt(node: Node | None) -> bool:
    cur = node
    while cur is not None:
        if cur.type == "class_definition":
            return _has_exempt_base(cur)
        if cur.type == "function_definition":
            return False
        cur = cur.parent
    return False


def _is_exempt_py_function(fn: Node) -> bool:
    name = node_text(fn.child_by_field_name("name")) or ""
    if name in EXEMPT_DUNDERS or _has_exempt_decorator(fn.parent):
        return True
    parent = fn.parent
    start = parent.parent if parent is not None and parent.type == "decorated_definition" else parent
    return _enclosing_class_is_exempt(start)


def _stub_kind_of_py_body(fn: Node) -> tuple[str, Node] | None:
    body = fn.child_by_field_name("body")
    if body is None:
        return None
    stmts = [c for c in body.named_children if c.type != "comment" and not is_docstring(c)]
    if len(stmts) != 1:
        return None
    only = stmts[0]
    if only.type == "pass_statement":
        return "pass", only
    if only.type == "ellipsis" or (
        only.type == "expression_statement" and only.named_child_count == 1 and only.named_child(0).type == "ellipsis"
    ):
        return "...", only
    if only.type == "raise_statement" and only.named_child_count >= 1:
        exc = only.named_child(0)
        name = callee_of(exc) if exc.type == "call" else (node_text(exc) or "")
        if name.rsplit(".", 1)[-1] == "NotImplementedError":
            return "NotImplementedError", only
    return None


def _py_placeholder_returns(parsed: ParsedFile) -> Iterator[Finding]:
    for ret in parsed.nodes_of("return_statement"):
        if ret.named_child_count != 1:
            continue
        val = ret.named_child(0)
        if val.type != "string":
            continue
        raw = parsed.text_of(val) or ""
        inner = _strip_quotes(raw)
        if inner is not None and PLACEHOLDER_TEXT.match(inner):
            yield Finding(parsed.path, line_of(ret), CHECK_ID, Severity.ERROR, PLACEHOLDER_RETURN_MSG.format(raw))


def _is_noop_none_method(parsed: ParsedFile, fn: Node) -> bool:
    ret = fn.child_by_field_name("return_type")
    if ret is None or (parsed.text_of(ret) or "").strip() != "None":
        return False
    parent = fn.parent
    cur = parent.parent if parent is not None and parent.type == "decorated_definition" else parent
    while cur is not None:
        if cur.type == "class_definition":
            return True
        if cur.type == "function_definition":
            return False
        cur = cur.parent
    return False


def _python_stubs(parsed: ParsedFile) -> Iterator[Finding]:
    if parsed.path.endswith(".pyi"):
        return
    for fn in parsed.nodes_of("function_definition"):
        if _is_exempt_py_function(fn):
            continue
        stub = _stub_kind_of_py_body(fn)
        if stub is None:
            continue
        kind, node = stub
        if kind == "NotImplementedError":
            yield Finding(parsed.path, line_of(node), CHECK_ID, Severity.ERROR, NOT_IMPL_MSG)
        elif not _is_noop_none_method(parsed, fn):
            name = parsed.text_of(fn.child_by_field_name("name")) or "<anonymous>"
            yield Finding(parsed.path, line_of(node), CHECK_ID, Severity.WARNING, EMPTY_STUB_MSG.format(kind, name))
    yield from _py_placeholder_returns(parsed)


def _sole_script_throw(fn: Node) -> Node | None:
    body = fn.child_by_field_name("body")
    if body is None or body.type != "statement_block":
        return None
    stmts = [c for c in body.named_children if c.type != "comment"]
    return stmts[0] if len(stmts) == 1 and stmts[0].type == "throw_statement" else None


def _script_stubs(parsed: ParsedFile) -> Iterator[Finding]:
    if parsed.path.endswith((".d.ts", ".d.mts", ".d.cts")):
        return
    for fn in parsed.nodes_of(*SCRIPT_FN_KINDS):
        throw = _sole_script_throw(fn)
        if throw is None:
            continue
        text = parsed.text_of(throw) or ""
        if "Error" in text and THROW_STUB_TEXT.search(text):
            yield Finding(parsed.path, line_of(throw), CHECK_ID, Severity.ERROR, SCRIPT_THROW_MSG.format(text[:60]))
    for ret in parsed.nodes_of("return_statement"):
        if ret.named_child_count != 1:
            continue
        val = ret.named_child(0)
        if val.type not in {"string", "template_string"}:
            continue
        raw = parsed.text_of(val) or ""
        inner = _strip_quotes(raw)
        if inner is not None and PLACEHOLDER_TEXT.match(inner):
            yield Finding(parsed.path, line_of(ret), CHECK_ID, Severity.ERROR, PLACEHOLDER_RETURN_MSG.format(raw))


def check_production_stubs(parsed: ParsedFile) -> list[Finding]:
    if parsed.is_test or FIXTURE_PATH_RE.search(parsed.path) is not None:
        return []
    if parsed.language == "python":
        return list(_python_stubs(parsed))
    if parsed.language in SCRIPT_LANGUAGE_SET:
        return list(_script_stubs(parsed))
    return []


CHECK = FileCheck(
    check_id=CHECK_ID,
    title="Unimplemented Production Stubs and Placeholders",
    summary=(
        "Non-test production functions containing unimplemented stubs (Python raise NotImplementedError, bare pass/... "
        "outside @abstractmethod/@overload/ABC/Protocol/Exception classes; JS/TS throw new Error('not implemented'/'TODO')) "
        "or returning literal placeholder strings ('TODO', 'FIXME', 'TBD', 'placeholder', 'not implemented')."
    ),
    run=requiring(lambda p: not p.is_test, check_production_stubs),
)
