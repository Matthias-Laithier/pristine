from collections import defaultdict
from collections.abc import Iterable
from dataclasses import dataclass

MINIMUM_STATEMENTS = 6
MINIMUM_FLAT_STATEMENTS = 8
MAX_WITNESS_PAIRS = 4
RECORD_PARTS = 4


class ScopeCounter:
    __slots__ = ("_next",)

    def __init__(self) -> None:
        self._next = 0

    def next_id(self) -> int:
        current = self._next
        self._next = current + 1
        return current


@dataclass(frozen=True, slots=True)
class StructuralBody:
    path: str
    line: int
    name: str
    structural_hash: str
    exact_hash: str
    bindings: tuple[str, ...]


def encode_record(
    line: int, structural_hash: str, exact_hash: str, name: str, bindings: tuple[str, ...]
) -> tuple[int, str]:
    joined = ",".join(bindings)
    return line, f"{structural_hash}\x1f{exact_hash}\x1f{name}\x1f{joined}"


def decode_record(path: str, line: int, payload: str) -> StructuralBody | None:
    parts = payload.split("\x1f")
    if len(parts) != RECORD_PARTS:
        return None
    structural_hash, exact_hash, name, joined = parts
    if not structural_hash or not exact_hash or not name:
        return None
    bindings = tuple(joined.split(",")) if joined else ()
    return StructuralBody(path, line, name, structural_hash, exact_hash, bindings)


def renamed_pairs(primary: tuple[str, ...], other: tuple[str, ...]) -> list[tuple[str, str]]:
    if len(primary) != len(other):
        return []
    seen: set[tuple[str, str]] = set()
    pairs: list[tuple[str, str]] = []
    for left, right in zip(primary, other, strict=True):
        if left != right and (left, right) not in seen:
            seen.add((left, right))
            pairs.append((left, right))
    return pairs


def format_witness(primary: tuple[str, ...], other: tuple[str, ...]) -> str:
    pairs = renamed_pairs(primary, other)
    if not pairs:
        return ""
    shown = ", ".join(f"{left}->{right}" for left, right in pairs[:MAX_WITNESS_PAIRS])
    suffix = ", ..." if len(pairs) > MAX_WITNESS_PAIRS else ""
    return f" (renamed: {shown}{suffix})"


def distinct_counterparts(reported: StructuralBody, group: list[StructuralBody]) -> list[StructuralBody]:
    seen_exact = {reported.exact_hash}
    counterparts: list[StructuralBody] = []
    for member in group:
        if member.exact_hash in seen_exact:
            continue
        seen_exact.add(member.exact_hash)
        counterparts.append(member)
    return counterparts


def group_structural_clones(bodies: Iterable[StructuralBody]) -> list[list[StructuralBody]]:
    by_shape: dict[str, list[StructuralBody]] = defaultdict(list)
    for body in bodies:
        by_shape[body.structural_hash].append(body)
    groups = [
        sorted(members, key=lambda body: (body.path, body.line, body.name))
        for members in by_shape.values()
        if len(members) > 1 and len({member.exact_hash for member in members}) > 1
    ]
    return sorted(groups, key=lambda group: (group[0].path, group[0].line, group[0].name))
