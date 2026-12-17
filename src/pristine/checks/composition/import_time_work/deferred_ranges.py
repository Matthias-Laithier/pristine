from bisect import bisect_left
from operator import attrgetter

lazy from tree_sitter import Node

_START = attrgetter("start_byte")


def deferred_ranges(bt: dict[str, list[Node]], *, py: bool) -> list[tuple[int, int]]:
    js_skip = ("arrow_function", "function_declaration", "function_expression", "generator_function_declaration")
    nodes = bt.get("function_definition" if py else "method_definition", ())
    raw = [(b.start_byte, b.end_byte) for n in nodes if (b := n.child_by_field_name("body")) is not None]
    if not py:
        raw.extend((n.start_byte, n.end_byte) for k in js_skip for n in bt.get(k, ()))
        raw.sort()
    merged = raw[:1]
    for start, end in raw[1:]:
        if start <= merged[-1][1]:
            merged[-1] = merged[-1][0], max(merged[-1][1], end)
        else:
            merged.append((start, end))
    return merged


def outside(nodes: list[Node], skips: list[tuple[int, int]]) -> list[Node]:
    if not skips:
        return nodes
    out, si, i = list[Node](), 0, 0
    while i < len(nodes):
        while si < len(skips) and skips[si][1] <= nodes[i].start_byte:
            si += 1
        if si < len(skips) and skips[si][0] <= nodes[i].start_byte:
            i = bisect_left(nodes, skips[si][1], i + 1, key=_START)
            continue
        out.append(nodes[i])
        i += 1
    return out
