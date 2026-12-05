from collections.abc import Callable
from dataclasses import dataclass
from functools import cached_property


@dataclass
class Declaration:
    names: set[str]
    read_references: Callable[[], set[str]]
    source_text: str | None = None

    @cached_property
    def references(self) -> set[str]:
        return self.read_references() - self.names


def dependency_suffix(declarations: list[Declaration], dependencies: set[str]) -> list[Declaration] | None:
    remaining = set(dependencies)
    for index in range(len(declarations) - 1, -1, -1):
        remaining -= declarations[index].names
        if not remaining:
            return declarations[index:]
    return None


def all_covered(related: set[str], suffix: list[Declaration]) -> bool:
    return all(not related.isdisjoint(d.names) for d in suffix)


def _expand_step(work: set[str], pending: list[Declaration], known_names: set[str]) -> tuple[bool, list[Declaration]]:
    grown, next_pending = False, list[Declaration]()
    for decl in pending:
        matched = not work.isdisjoint(decl.names) or (
            (decl.source_text is None or any(name in decl.source_text for name in work))
            and not work.isdisjoint(decl.references)
        )
        if not matched:
            next_pending.append(decl)
            continue
        before = len(work)
        work.update(decl.names)
        work.update(decl.references & known_names)
        grown = grown or len(work) > before
    return grown, next_pending


def expand_related(
    related: set[str], declarations: list[Declaration], known_names: set[str], suffix: list[Declaration]
) -> set[str]:
    work, pending = set(related), list(declarations)
    while not all_covered(work, suffix):
        grown, pending = _expand_step(work, pending, known_names)
        if not grown:
            break
    return work
