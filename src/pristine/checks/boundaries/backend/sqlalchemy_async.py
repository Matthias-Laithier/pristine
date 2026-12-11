lazy from tree_sitter import Node

from pristine.checks.boundaries.backend.sqlalchemy_queries.rules import (
    repository_commit_findings,
    unbounded_route_all_findings,
)
from pristine.checks.definitions import FileCheck
from pristine.reports.findings import Finding, Severity
from pristine.syntax.calls import callee_of
from pristine.syntax.parsing import ParsedFile, line_of, subtree_nodes
from pristine.syntax.python_calls import import_bindings, keyword_values, positional_arguments, qualified_callee
from pristine.syntax.python_strings import is_constant_string

CHECK_ID = "SAFE-31"
ASYNC_SESSIONMAKER_CALLS = frozenset(
    {"sqlalchemy.ext.asyncio.async_sessionmaker", "sqlalchemy.ext.asyncio.session.async_sessionmaker"}
)
SESSIONMAKER_CALLS = frozenset({"sqlalchemy.orm.sessionmaker", "sqlalchemy.orm.session.sessionmaker"})
ENGINE_CALLS = frozenset(
    {"sqlalchemy.create_engine", "sqlalchemy.engine.create_engine"}
    | {"sqlalchemy.ext.asyncio.create_async_engine", "sqlalchemy.ext.asyncio.engine.create_async_engine"}
)
NON_POOLED_CLASSES = frozenset({"NullPool", "StaticPool"})
RELATIONSHIP_CALLS = frozenset({"sqlalchemy.orm.relationship", "sqlalchemy.orm.relationships.relationship"})
ALL_SA_CALLS = ASYNC_SESSIONMAKER_CALLS | SESSIONMAKER_CALLS | ENGINE_CALLS | RELATIONSHIP_CALLS
SA_PREFIXES = frozenset(".".join(p[:i]) for t in ALL_SA_CALLS for p in (t.split("."),) for i in range(1, len(p) + 1))
SA_TOKENS = ("sessionmaker", "create_engine", "create_async_engine", "relationship")


def _resolved_tail(parsed: ParsedFile, node: Node, bindings: dict[str, str]) -> str:
    raw = parsed.text_of(node) or ""
    return (qualified_callee(raw, bindings) or raw).rsplit(".", 1)[-1]


def _is_sqlite_url(parsed: ParsedFile, arguments: list[Node], keywords: dict[str, Node]) -> bool:
    positional = positional_arguments(arguments)
    url_node = positional[0] if positional else keywords.get("url")
    if url_node is None or url_node.type != "string":
        return False
    first = next((c for c in url_node.named_children if c.type == "string_content"), None)
    return (parsed.text_of(first) or "").lower().startswith("sqlite")


def _is_implicit_lazy(parsed: ParsedFile, lazy_node: Node | None) -> bool:
    if lazy_node is None or lazy_node.type == "true":
        return True
    if lazy_node.type != "string" or not is_constant_string(lazy_node):
        return False
    return "".join(parsed.text_of(c) or "" for c in lazy_node.named_children if c.type == "string_content") == "select"


def _is_write_only_relationship(parsed: ParsedFile, call: Node, bindings: dict[str, str]) -> bool:
    parent = call.parent
    annotation = (
        parent.child_by_field_name("type")
        if parent is not None and parent.type == "assignment" and parent.child_by_field_name("right") == call
        else None
    )
    if annotation is None or "WriteOnlyMapped" not in parsed.text:
        return False
    return any(
        n.type in {"identifier", "attribute"} and _resolved_tail(parsed, n, bindings) == "WriteOnlyMapped"
        for n in subtree_nodes(annotation)
    )


def _sessionmaker_finding(
    parsed: ParsedFile, call: Node, raw: str, qualified: str, keywords: dict[str, Node], bindings: dict[str, str]
) -> Finding | None:
    if qualified not in ASYNC_SESSIONMAKER_CALLS:
        cls = keywords.get("class_")
        if cls is None or _resolved_tail(parsed, cls, bindings) != "AsyncSession":
            return None
    if (expire := keywords.get("expire_on_commit")) is not None and expire.type == "false":
        return None
    msg = f"'{raw}()' without 'expire_on_commit=False' causes MissingGreenlet on post-commit attribute access; pass expire_on_commit=False"
    return Finding(parsed.path, line_of(call), CHECK_ID, Severity.ERROR, msg)


def _engine_finding(
    parsed: ParsedFile, call: Node, raw: str, args: list[Node], keywords: dict[str, Node], bindings: dict[str, str]
) -> Finding | None:
    poolclass = keywords.get("poolclass")
    if _is_sqlite_url(parsed, args, keywords) or (
        poolclass is not None and _resolved_tail(parsed, poolclass, bindings) in NON_POOLED_CLASSES
    ):
        return None
    if (pre_ping := keywords.get("pool_pre_ping")) is not None and pre_ping.type == "true":
        return None
    msg = f"'{raw}()' missing 'pool_pre_ping=True' can fail on stale pooled connections; pass pool_pre_ping=True"
    return Finding(parsed.path, line_of(call), CHECK_ID, Severity.WARNING, msg)


def _call_finding(
    parsed: ParsedFile, call: Node, bindings: dict[str, str], heads: set[str], *, has_asyncio: bool
) -> Finding | None:
    raw = callee_of(call)
    if raw.partition(".")[0] not in heads or (qualified := qualified_callee(raw, bindings)) not in ALL_SA_CALLS:
        return None
    args_node = call.child_by_field_name("arguments")
    args = None if args_node is None else args_node.named_children
    if args is None or any(arg.type == "dictionary_splat" for arg in args):
        return None
    keywords = keyword_values(args)
    if qualified in RELATIONSHIP_CALLS:
        if not _is_implicit_lazy(parsed, keywords.get("lazy")) or _is_write_only_relationship(parsed, call, bindings):
            return None
        sev = Severity.ERROR if has_asyncio else Severity.WARNING
        msg = f"'{raw}()' uses implicit lazy loading; specify explicit lazy='raise', 'selectin', 'joined', or 'noload'"
        return Finding(parsed.path, line_of(call), CHECK_ID, sev, msg)
    if qualified in ENGINE_CALLS:
        return _engine_finding(parsed, call, raw, args, keywords, bindings)
    return _sessionmaker_finding(parsed, call, raw, qualified, keywords, bindings)


def _core_sa_findings(parsed: ParsedFile) -> list[Finding]:
    text = parsed.text
    if "sqlalchemy" not in text or not any(tok in text for tok in SA_TOKENS) or not (calls := parsed.nodes_of("call")):
        return []
    bindings = import_bindings(parsed)
    if not (heads := {k for k, v in bindings.items() if v in SA_PREFIXES}):
        return []
    has_asyncio = (
        "relationship" in text
        and "sqlalchemy.ext.asyncio" in text
        and any(
            "sqlalchemy.ext.asyncio" in (parsed.text_of(n) or "")
            for n in parsed.nodes_of("import_statement", "import_from_statement")
        )
    )
    return [
        f for call in calls if (f := _call_finding(parsed, call, bindings, heads, has_asyncio=has_asyncio)) is not None
    ]


def check_sqlalchemy_async(parsed: ParsedFile) -> list[Finding]:
    if parsed.language != "python" or parsed.is_test:
        return []
    findings = _core_sa_findings(parsed)
    findings.extend(unbounded_route_all_findings(parsed, CHECK_ID))
    findings.extend(repository_commit_findings(parsed, CHECK_ID))
    return sorted(findings, key=lambda finding: finding.line) if len(findings) > 1 else findings


CHECK = FileCheck(
    check_id=CHECK_ID,
    title="SQLAlchemy Async Session and Pool Safety",
    summary=(
        "SQLAlchemy async_sessionmaker or sessionmaker(class_=AsyncSession) missing expire_on_commit=False, "
        "create_engine / create_async_engine missing pool_pre_ping=True (non-SQLite), relationship() using "
        "implicit lazy loading, unbounded .all() queries in API route handlers, and session.commit() inside "
        "repository/DAL modules. Calls unpacking **kwargs and tests are exempt."
    ),
    run=check_sqlalchemy_async,
)
