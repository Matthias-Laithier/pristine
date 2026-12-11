import sys
from math import ceil

from pristine.checks.core.readability.function_clones.extraction_cache import ExtractionCache, read_stable_text
from pristine.checks.core.readability.function_clones.scripts import (
    SCRIPT_FILES_PER_WORKER,
    SYNTAX_RECOVERY_REASON,
    has_generated_header,
    read_signature,
    stat_signature_of,
)
from pristine.checks.core.readability.structural_clones.python_shapes import python_structural_records
from pristine.checks.core.readability.structural_clones.records import (
    StructuralBody,
    decode_record,
    group_structural_clones,
)
from pristine.files.classification import is_generated
from pristine.imports.python_statements import parse_python_ast
from pristine.imports.repository.session import StatMap, session_read_source
from pristine.reports.findings import Finding, FindingKind, Severity
from pristine.reports.outcomes import (
    Checked,
    CloneBlockRecord,
    Outcome,
    Signature,
    Skipped,
    Unchecked,
    pending_worker_outcomes,
)
from pristine.services.grammars import SCRIPT_LANGUAGES
from pristine.services.isolated_inspection import default_jobs, inspect_in_workers

_DEFAULT_INSPECT: object = inspect_in_workers
WORKER_COMMAND = (sys.executable, "-m", "pristine.checks.core.readability.structural_clones.worker")
PY_CACHE_NAME = "clones-py-structural-v1"
JS_CACHE_NAME = "clones-js-structural-v1"
ROW_FIELDS = 2
_PARSE_FAILURES = frozenset(
    f"could not parse as {language}: the parser recovered from a syntax error" for language in SCRIPT_LANGUAGES
)

type ScriptResult = list[CloneBlockRecord] | str


def _decode_rows(entry: list[object]) -> ScriptResult | None:
    if len(entry) != 1:
        return None
    raw = entry[0]
    if isinstance(raw, str) and raw == SYNTAX_RECOVERY_REASON:
        return raw
    if not isinstance(raw, list):
        return None
    rows: list[CloneBlockRecord] = [
        (line, payload)
        for row in raw
        if isinstance(row, list)
        and len(row) == ROW_FIELDS
        and type(line := row[0]) is int
        and isinstance(payload := row[1], str)
    ]
    return rows if len(rows) == len(raw) else None


def _encode_rows(records: tuple[CloneBlockRecord, ...] | list[CloneBlockRecord]) -> list[list[object]]:
    return [[line, payload] for line, payload in records]


def _decoded_bodies(path: str, records: list[CloneBlockRecord]) -> list[StructuralBody]:
    return [body for line, payload in records if (body := decode_record(path, line, payload)) is not None]


def _python_records_from_text(text: str) -> list[CloneBlockRecord]:
    if is_generated(text) or "def " not in text:
        return []
    tree = parse_python_ast(text)
    return [] if tree is None else list(python_structural_records(tree))


def _harvest_python(
    path: str, outcome: Outcome, stats: StatMap, cache: ExtractionCache | None
) -> list[CloneBlockRecord] | None:
    sig = stat_signature_of(path, stats)
    if isinstance(outcome, Checked):
        records = list(outcome.structural_blocks)
        if cache is not None and sig is not None:
            cache.record(path, sig, _encode_rows(records))
        return records
    if isinstance(outcome, Skipped) and outcome.reason == "generated file":
        if cache is not None and sig is not None:
            cache.record(path, sig, [])
        return []
    return None


def _python_records(path: str, cache: ExtractionCache | None) -> list[CloneBlockRecord]:
    hit, sig = (None, None) if cache is None else cache.lookup(path, _decode_rows)
    if isinstance(hit, list):
        return hit
    if cache is not None and sig is not None and (text := read_stable_text(path, sig)) is not None:
        records = _python_records_from_text(text)
        cache.record(path, sig, _encode_rows(records))
        return records
    source = session_read_source(path)
    return [] if source is None else _python_records_from_text(source.text)


def python_structural_groups(paths: list[str], stats: StatMap) -> list[list[StructuralBody]]:
    if not paths:
        return []
    outcomes = pending_worker_outcomes()
    cache = ExtractionCache.open(PY_CACHE_NAME, stats)
    bodies: list[StructuralBody] = []
    for path in paths:
        outcome = None if outcomes is None else outcomes.get(path)
        harvested = None if outcome is None else _harvest_python(path, outcome, stats, cache)
        records = _python_records(path, cache) if harvested is None else harvested
        bodies.extend(_decoded_bodies(path, records))
    if cache is not None:
        cache.save()
    return group_structural_clones(bodies)


def _harvest_script(outcome: Outcome) -> ScriptResult | None:
    if isinstance(outcome, Checked):
        return list(outcome.structural_blocks)
    return SYNTAX_RECOVERY_REASON if isinstance(outcome, Unchecked) and outcome.reason in _PARSE_FAILURES else None


def _run_script_workers(paths: list[str], stats: StatMap) -> dict[str, ScriptResult]:
    cache = ExtractionCache.open(JS_CACHE_NAME, stats)
    results: dict[str, ScriptResult] = {}
    pending: dict[str, Signature | None] = {}
    for path in paths:
        hit, sig = (None, None) if cache is None else cache.lookup(path, _decode_rows)
        if hit is None:
            pending[path] = sig
        else:
            results[path] = hit
    if not pending:
        return results
    jobs = min(default_jobs(), ceil(len(pending) / SCRIPT_FILES_PER_WORKER))
    for path, outcome in inspect_in_workers(list(pending), jobs, WORKER_COMMAND).items():
        if isinstance(outcome, Checked):
            recovery = outcome.findings and outcome.findings[0].message == SYNTAX_RECOVERY_REASON
            results[path] = SYNTAX_RECOVERY_REASON if recovery else list(outcome.structural_blocks)
        else:
            results[path] = outcome.reason
        if cache is not None and (sig := read_signature(path, outcome)) is not None and sig == pending[path]:
            entry = results[path]
            stored: object = entry if isinstance(entry, str) else _encode_rows(entry)
            cache.record(path, sig, stored)
    if cache is not None:
        cache.save()
    return results


def _combined_script_results(paths: list[str], stats: StatMap) -> dict[str, ScriptResult]:
    if inspect_in_workers is not _DEFAULT_INSPECT:
        return _run_script_workers(paths, stats)
    outcomes = pending_worker_outcomes()
    if outcomes is None or not outcomes:
        return _run_script_workers(paths, stats)
    cache = ExtractionCache.open(JS_CACHE_NAME, stats)
    results, missing = dict[str, ScriptResult](), list[str]()
    for path in paths:
        outcome = outcomes.get(path)
        if isinstance(outcome, Skipped) and outcome.reason == "generated file" and has_generated_header(path, stats):
            continue
        if outcome is None or (harvested := _harvest_script(outcome)) is None:
            missing.append(path)
            continue
        results[path] = harvested
        if cache is not None and (sig := read_signature(path, outcome) or stat_signature_of(path, stats)) is not None:
            stored: object = harvested if isinstance(harvested, str) else _encode_rows(harvested)
            cache.record(path, sig, stored)
    if cache is not None:
        cache.save()
    if missing:
        results.update(_run_script_workers(missing, stats))
    return results


def script_structural_groups(paths: list[str], stats: StatMap) -> tuple[list[list[StructuralBody]], list[Finding]]:
    if not paths:
        return [], []
    bodies: list[StructuralBody] = []
    failures: list[Finding] = []
    for path, result in sorted(_combined_script_results(paths, stats).items()):
        if isinstance(result, str):
            failures.append(Finding(path, 1, "STR-22", Severity.ERROR, result, FindingKind.VERIFICATION))
        else:
            bodies.extend(_decoded_bodies(path, result))
    return group_structural_clones(bodies), failures
