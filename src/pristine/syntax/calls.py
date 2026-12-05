from collections.abc import Iterator
from dataclasses import dataclass

lazy from tree_sitter import Node

from pristine.reports.findings import Severity
from pristine.syntax.parsing import ParsedFile, compact_text, typed_nodes

UNKNOWN_ARGUMENT_KINDS = frozenset({"list_splat", "dictionary_splat", "spread_element"})


@dataclass(frozen=True)
class BoundedCall:
    bound: str
    position: int | None
    severity: Severity
    fix: str


def compact_str(text: str) -> str:
    return "".join(text.split()) if (" " in text or "\n" in text or "\t" in text or "\r" in text) else text


def callee_of(call: Node) -> str:
    return compact_text(call.child_by_field_name("function"))


def _ascii_calls(source: ParsedFile, call_kind: str) -> Iterator[tuple[Node, str, list[Node]]]:
    text = source.text
    for node in source.nodes_by_type.get(call_kind, ()):
        if (arguments := node.child_by_field_name("arguments")) is None:
            continue
        fn = node.child_by_field_name("function")
        callee = "" if fn is None else compact_str(text[fn.start_byte : fn.end_byte])
        yield node, callee, arguments.named_children


def calls_of(source: Node | ParsedFile, call_kind: str) -> Iterator[tuple[Node, str, list[Node]]]:
    if isinstance(source, ParsedFile) and source.is_ascii:
        yield from _ascii_calls(source, call_kind)
        return
    for node in typed_nodes(source, call_kind):
        arguments = node.child_by_field_name("arguments")
        if arguments is not None:
            yield node, callee_of(node), arguments.named_children


def has_unknown_argument(arguments: list[Node]) -> bool:
    return any(argument.type in UNKNOWN_ARGUMENT_KINDS for argument in arguments)
