from collections import defaultdict
from collections.abc import Iterator

lazy from tree_sitter import Node

from pristine.reports.findings import Finding, Severity
from pristine.syntax.calls import callee_of
from pristine.syntax.parsing import ParsedFile, line_of, node_text, owned_nodes
from pristine.syntax.python_calls import qualified_callee

SCOPE_BREAK = frozenset({"function_definition", "lambda"})
CLOSEABLE = frozenset({"httpx.AsyncClient", "httpx.Client", "aiohttp.ClientSession", "asyncpg.create_pool"})
CLOSEABLE_TAILS = frozenset({"create_async_engine", "create_engine", "AsyncOpenAI", "AsyncAnthropic", "Mistral"})
ASYNC_CLEANUP = frozenset({"aclose", "__aexit__"})
CLEANUP = frozenset({"close", "dispose"}) | ASYNC_CLEANUP
ENTER = frozenset({"enter_context", "enter_async_context"})
IDENT_ATTR = frozenset({"identifier", "attribute"})
LIFE_MSG = "lifespan creates '{callee}()' before yield without .close()/.aclose()/.dispose() after yield"


def arg_targets(call: Node, kinds: frozenset[str], allowed: set[str] | None = None) -> list[str]:
    args = call.child_by_field_name("arguments")
    if args is None:
        return []
    vals = [a.child_by_field_name("value") if a.type == "keyword_argument" else a for a in args.named_children]
    names = [t for v in vals if v is not None and v.type in kinds and (t := node_text(v)) is not None]
    return names if allowed is None else [n for n in names if n in allowed]


def _is_closeable_unmanaged(call: Node, bindings: dict[str, str]) -> bool:
    raw = callee_of(call)
    qualified = qualified_callee(raw, bindings) or raw
    tail = qualified.rsplit(".", 1)[-1]
    is_redis = qualified.endswith((".Redis", ".Redis.from_url")) or (
        qualified.startswith("redis.") and tail == "from_url"
    )
    if (
        qualified not in CLOSEABLE
        and not is_redis
        and raw not in {"Redis", "Redis.from_url"}
        and tail not in CLOSEABLE_TAILS
    ):
        return False
    holder = call.parent
    while holder is not None and holder.type not in SCOPE_BREAK:
        if holder.type == "with_item" or (holder.type == "call" and callee_of(holder).rsplit(".", 1)[-1] in ENTER):
            return False
        holder = holder.parent
    return True


def _is_awaited(node: Node) -> bool:
    parent = node.parent
    while parent is not None and parent.type == "parenthesized_expression":
        parent = parent.parent
    return parent is not None and parent.type == "await"


def _record_lifespan(node: Node, yb: int, managed: set[str], aliases: dict[str, set[str]]) -> None:
    if node.start_byte > yb:
        recv, dot, method = (callee_of(node) if node.type == "call" else "").rpartition(".")
        if dot and method in CLEANUP and (method not in ASYNC_CLEANUP or _is_awaited(node)):
            managed.add(recv)
        return
    if node.type == "assignment":
        left, right = node.child_by_field_name("left"), node.child_by_field_name("right")
        if left and right and left.type in IDENT_ATTR and right.type in IDENT_ATTR:
            lt, rt = node_text(left) or "", node_text(right) or ""
            aliases[lt].add(rt)
            aliases[rt].add(lt)
    elif node.type == "with_item":
        val = node.child_by_field_name("value")
        inner = val.named_children[0] if val is not None and val.type == "as_pattern" and val.named_children else val
        if inner is not None and inner.type in IDENT_ATTR and (name := node_text(inner)) is not None:
            managed.add(name)
    elif node.type == "call" and callee_of(node).rsplit(".", 1)[-1] in ENTER:
        managed.update(arg_targets(node, IDENT_ATTR))


def lifespan_findings(parsed: ParsedFile, body: Node, bindings: dict[str, str], check_id: str) -> Iterator[Finding]:
    nodes = list(owned_nodes(body, SCOPE_BREAK))
    yb = next((n.start_byte for n in nodes if n.type == "yield"), None)
    if yb is None:
        return
    managed, aliases = set[str](), defaultdict[str, set[str]](set)
    for node in nodes:
        _record_lifespan(node, yb, managed, aliases)
    for node in nodes:
        if node.start_byte >= yb or node.type != "call" or not _is_closeable_unmanaged(node, bindings):
            continue
        holder = node.parent.parent if node.parent is not None and node.parent.type == "await" else node.parent
        left = holder.child_by_field_name("left") if holder is not None and holder.type == "assignment" else None
        target = node_text(left) if left is not None and left.type in IDENT_ATTR else None
        if not (({target, *aliases.get(target, ())} if target is not None else set()) & managed):
            yield Finding(parsed.path, line_of(node), check_id, Severity.ERROR, LIFE_MSG.format(callee=callee_of(node)))
