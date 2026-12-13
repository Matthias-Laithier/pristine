from bisect import bisect_left
from collections.abc import Set as AbstractSet
from operator import attrgetter

lazy from tree_sitter import Node

from pristine.checks.core.placement.global_placement.references import identifiers, is_plain_identifier
from pristine.syntax.parsing import ParsedFile

_start_byte = attrgetter("start_byte")


def _identifier_groups(parsed: ParsedFile) -> tuple[list[Node], ...]:
    return tuple(nodes for kind, nodes in parsed.nodes_by_type.items() if "identifier" in kind)


def indexed_identifiers(node: Node, parsed: ParsedFile, names: AbstractSet[str] | None = None) -> set[str]:
    if node.named_child_count == 0:
        found = identifiers(node, parsed.text_of)
        return found if names is None else set(found & names)
    start, end = node.start_byte, node.end_byte
    check_attributes = "attribute" in parsed.nodes_by_type
    return {
        name
        for nodes in parsed.shared(tuple, _identifier_groups)
        for child in nodes[bisect_left(nodes, start, key=_start_byte) : bisect_left(nodes, end, key=_start_byte)]
        if child.end_byte <= end
        for name in (parsed.text_of(child) or "",)
        if (names is None or name in names) and (not check_attributes or is_plain_identifier(child))
    }
