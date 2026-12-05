from collections import defaultdict

from pristine.checks.core.readability.function_clones.bodies import (
    FunctionBody,
    TextBlock,
    function_bodies,
    repeated_blocks,
    text_blocks,
)
from pristine.checks.core.readability.function_clones.extraction_cache import ExtractionCache, read_stable_text
from pristine.files.classification import is_generated
from pristine.imports.repository import StatMap, session_read_source
from pristine.reports.outcomes import Signature

BLOCK_ENTRY_FIELDS = 2
BODY_ENTRY_FIELDS = 3


def _decode_blocks(entry: list[object]) -> list[tuple[int, str]] | None:
    if len(entry) != BLOCK_ENTRY_FIELDS or type(entry[0]) is not bool or not isinstance(entry[1], list):
        return None
    if not entry[1]:
        return []
    blocks: list[tuple[int, str]] = [
        (line, key)
        for row in entry[1]
        if isinstance(row, list)
        and len(row) == BLOCK_ENTRY_FIELDS
        and type(line := row[0]) is int
        and isinstance(key := row[1], str)
    ]
    return blocks if len(blocks) == len(entry[1]) else None


def _decode_bodies(entry: list[object], lines: set[int], path: str) -> list[FunctionBody] | None:
    if len(entry) != BLOCK_ENTRY_FIELDS or entry[0] != sorted(lines) or not isinstance(entry[1], list):
        return None
    bodies = [
        FunctionBody(path, line, name, shape)
        for row in entry[1]
        if isinstance(row, list)
        and len(row) == BODY_ENTRY_FIELDS
        and type(line := row[0]) is int
        and line in lines
        and isinstance(name := row[1], str)
        and isinstance(shape := row[2], str)
    ]
    return bodies if len(bodies) == len(entry[1]) else None


def _blocks(path: str, cache: ExtractionCache | None) -> tuple[list[TextBlock], str | None, Signature | None]:
    hit, sig = (None, None) if cache is None else cache.lookup(path, _decode_blocks)
    if hit is not None:
        return [TextBlock(path, line, key) for line, key in hit], None, sig
    if cache is not None and sig is not None and (text := read_stable_text(path, sig)) is not None:
        generated = is_generated(text)
        blocks = [] if generated else list(text_blocks(path, text))
        cache.record(path, sig, generated, [[block.line, block.key] for block in blocks])
        return blocks, text, sig
    source = session_read_source(path)
    if source is None:
        return [], None, None
    return list(text_blocks(path, source.text)), source.text, None


def _confirmed(
    path: str, cached_text: str | None, sig: Signature | None, lines: set[int], cache: ExtractionCache | None
) -> list[FunctionBody]:
    if cache is not None and sig is not None:
        hit, current = cache.lookup(path, lambda entry: _decode_bodies(entry, lines, path))
        if hit is not None and current == sig:
            return hit
    text = cached_text if cached_text is not None else read_stable_text(path, sig)
    if text is None:
        return []
    bodies = function_bodies(path, text, lines)
    if cache is not None and sig is not None:
        cache.record(path, sig, sorted(lines), [[body.line, body.name, body.shape] for body in bodies])
    return bodies


def clone_groups(paths: list[str], stats: StatMap) -> list[list[FunctionBody]]:
    if not paths:
        return []
    cache = ExtractionCache.open("clones-py-v1", stats)
    sources: dict[str, tuple[str | None, Signature | None]] = {}
    blocks = []
    for path in paths:
        found, text, sig = _blocks(path, cache)
        if found:
            sources[path] = text, sig
            blocks.extend(found)
    if cache is not None:
        cache.save()
    keys = {(block.path, block.line): block.key for block in repeated_blocks(blocks)}
    if not keys:
        return []
    lines: dict[str, set[int]] = defaultdict(set)
    for path, line in keys:
        lines[path].add(line)
    confirmed = ExtractionCache.open("clones-py-confirmed-v1", stats)
    groups: dict[tuple[str, str], list[FunctionBody]] = defaultdict(list)
    for path in sorted(lines):
        text, sig = sources[path]
        for body in _confirmed(path, text, sig, lines[path], confirmed):
            groups[keys[body.path, body.line], body.shape].append(body)
    if confirmed is not None:
        confirmed.save()
    return [sorted(group, key=lambda body: (body.path, body.line)) for group in groups.values() if len(group) > 1]
