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
from pristine.imports.import_cache import stat_signature
from pristine.imports.repository.session import StatMap, session_read_source
from pristine.reports.outcomes import Checked, Outcome, Signature, Skipped, pending_worker_outcomes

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


def _fallback_text(path: str) -> str | None:
    source = session_read_source(path)
    return None if source is None else source.text


def _record_blocks(
    cache: ExtractionCache | None, path: str, sig: Signature | None, *, generated: bool, rows: list[list[object]]
) -> None:
    if cache is not None and sig is not None:
        cache.record(path, sig, generated, rows)


def _harvest_blocks(
    path: str, outcome: Outcome, stats: StatMap, cache: ExtractionCache | None
) -> tuple[list[TextBlock], str | None, Signature | None] | None:
    meta = stats.get(path)
    sig = None if meta is None else stat_signature(meta)
    if isinstance(outcome, Checked):
        found = [TextBlock(path, line, key) for line, key in outcome.py_blocks]
        _record_blocks(cache, path, sig, generated=False, rows=[[line, key] for line, key in outcome.py_blocks])
        return found, None, sig
    if isinstance(outcome, Skipped) and outcome.reason == "generated file":
        _record_blocks(cache, path, sig, generated=True, rows=[])
        return [], None, sig
    return None


def _confirmed(
    path: str, cached_text: str | None, sig: Signature | None, lines: set[int], cache: ExtractionCache | None
) -> list[FunctionBody]:
    if cache is not None and sig is not None:
        hit, current = cache.lookup(path, lambda entry: _decode_bodies(entry, lines, path))
        if hit is not None and current == sig:
            return hit
    text = cached_text
    if text is None:
        text = read_stable_text(path, sig) if sig is not None else _fallback_text(path)
    if text is None:
        return []
    bodies = function_bodies(path, text, lines)
    if cache is not None and sig is not None:
        cache.record(path, sig, sorted(lines), [[body.line, body.name, body.shape] for body in bodies])
    return bodies


def _collect_blocks(
    paths: list[str], stats: StatMap, outcomes: dict[str, Outcome] | None
) -> tuple[list[TextBlock], dict[str, tuple[str | None, Signature | None]]]:
    cache = ExtractionCache.open("clones-py-v1", stats)
    sources: dict[str, tuple[str | None, Signature | None]] = {}
    blocks: list[TextBlock] = []
    for path in paths:
        outcome = None if outcomes is None else outcomes.get(path)
        harvested = None if outcome is None else _harvest_blocks(path, outcome, stats, cache)
        found, text, sig = _blocks(path, cache) if harvested is None else harvested
        if found:
            sources[path] = text, sig
            blocks.extend(found)
    if cache is not None:
        cache.save()
    return blocks, sources


def clone_groups(paths: list[str], stats: StatMap) -> list[list[FunctionBody]]:
    if not paths:
        return []
    blocks, sources = _collect_blocks(paths, stats, pending_worker_outcomes())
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
