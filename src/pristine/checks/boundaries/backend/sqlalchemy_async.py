from collections.abc import Iterator
from pathlib import PurePath

lazy from tree_sitter import Node

from pristine.checks.definitions import FileCheck
from pristine.checks.prefilters import mentions_any, requiring
from pristine.files.path_roles import is_test_path
from pristine.reports.findings import Finding, Severity
from pristine.syntax.calls import callee_of
from pristine.syntax.parsing import ParsedFile, line_of, node_text
from pristine.syntax.python_calls import import_bindings, keyword_values, positional_arguments, qualified_callee
from pristine.syntax.python_strings import is_constant_string

CHECK_ID = "SAFE-31"
ASYNC_SESSIONMAKER_CALLS = frozenset(
    {
        "sqlalchemy.ext.asyncio.async_sessionmaker",
        "sqlalchemy.ext.asyncio.session.async_sessionmaker",
    }
)
SESSIONMAKER_CALLS = frozenset({"sqlalchemy.orm.sessionmaker", "sqlalchemy.orm.session.sessionmaker"})
ENGINE_CALLS = frozenset(
    {
        "sqlalchemy.create_engine",
        "sqlalchemy.engine.create_engine",
        "sqlalchemy.ext.asyncio.create_async_engine",
        "sqlalchemy.ext.asyncio.engine.create_async_engine",
    }
)
RELATIONSHIP_CALLS = frozenset({"sqlalchemy.orm.relationship", "sqlalchemy.orm.relationships.relationship"})
REQUIRED_TEXT = {"python": ("sqlalchemy", "async_sessionmaker", "create_async_engine", "create_engine", "relationship")}


def _imports_asyncio(parsed: ParsedFile) -> bool:
    imports = parsed.nodes_of("import_statement", "import_from_statement")
    return any("sqlalchemy.ext.asyncio" in (node_text(node) or "") for node in imports)


def _has_kwargs_splat(arguments: list[Node]) -> bool:
    return any(argument.type == "dictionary_splat" for argument in arguments)


def _is_sqlite_url(arguments: list[Node], keywords: dict[str, Node]) -> bool:
    positional = positional_arguments(arguments)
    url_node = positional[0] if positional else keywords.get("url")
    if url_node is None or url_node.type != "string":
        return False
    first = next((child for child in url_node.named_children if child.type == "string_content"), None)
    return (node_text(first) or "").lower().startswith("sqlite")


def _is_async_sessionmaker(qualified: str, keywords: dict[str, Node], bindings: dict[str, str]) -> bool:
    if qualified in ASYNC_SESSIONMAKER_CALLS:
        return True
    if qualified not in SESSIONMAKER_CALLS:
        return False
    class_node = keywords.get("class_")
    if class_node is None:
        return False
    raw = node_text(class_node) or ""
    return (qualified_callee(raw, bindings) or raw).rsplit(".", 1)[-1] == "AsyncSession"


def _is_implicit_lazy(lazy_node: Node | None) -> bool:
    if lazy_node is None or lazy_node.type == "true":
        return True
    if lazy_node.type != "string" or not is_constant_string(lazy_node):
        return False
    content = "".join(node_text(child) or "" for child in lazy_node.named_children if child.type == "string_content")
    return content == "select"


def _call_findings(parsed: ParsedFile, call: Node, bindings: dict[str, str], *, has_asyncio: bool) -> Iterator[Finding]:
    raw = callee_of(call)
    qualified = qualified_callee(raw, bindings)
    args_node = call.child_by_field_name("arguments")
    if qualified is None or args_node is None or _has_kwargs_splat(args_node.named_children):
        return
    args = args_node.named_children
    keywords = keyword_values(args)
    if _is_async_sessionmaker(qualified, keywords, bindings):
        expire = keywords.get("expire_on_commit")
        if expire is None or expire.type != "false":
            message = (
                f"'{raw}()' without 'expire_on_commit=False' causes MissingGreenlet on post-commit attribute access; "
                "pass expire_on_commit=False"
            )
            yield Finding(parsed.path, line_of(call), CHECK_ID, Severity.ERROR, message)
    if qualified in ENGINE_CALLS and not _is_sqlite_url(args, keywords):
        pre_ping = keywords.get("pool_pre_ping")
        if pre_ping is None or pre_ping.type != "true":
            message = (
                f"'{raw}()' missing 'pool_pre_ping=True' can fail on stale pooled connections; pass pool_pre_ping=True"
            )
            yield Finding(parsed.path, line_of(call), CHECK_ID, Severity.WARNING, message)
    if qualified in RELATIONSHIP_CALLS and _is_implicit_lazy(keywords.get("lazy")):
        severity = Severity.ERROR if has_asyncio else Severity.WARNING
        message = (
            f"'{raw}()' uses implicit lazy loading; specify explicit lazy='raise', 'selectin', 'joined', or 'noload'"
        )
        yield Finding(parsed.path, line_of(call), CHECK_ID, severity, message)


def check_sqlalchemy_async(parsed: ParsedFile) -> list[Finding]:
    if parsed.language != "python" or is_test_path(PurePath(parsed.path)):
        return []
    bindings = import_bindings(parsed)
    has_asyncio = _imports_asyncio(parsed)
    findings: list[Finding] = []
    for call in parsed.nodes_of("call"):
        findings.extend(_call_findings(parsed, call, bindings, has_asyncio=has_asyncio))
    return findings


CHECK = FileCheck(
    check_id=CHECK_ID,
    title="SQLAlchemy Async Session and Pool Safety",
    summary=(
        "SQLAlchemy async_sessionmaker or sessionmaker(class_=AsyncSession) missing expire_on_commit=False, "
        "create_engine / create_async_engine missing pool_pre_ping=True (non-SQLite), and relationship() using "
        "implicit lazy loading. Calls unpacking **kwargs and tests are exempt."
    ),
    run=requiring(mentions_any(REQUIRED_TEXT), check_sqlalchemy_async),
)
