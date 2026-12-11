import sys
from collections import defaultdict
from dataclasses import dataclass
from math import ceil
from operator import itemgetter

from pristine.checks.core.readability.function_clones.extraction_cache import ExtractionCache, _read_header
from pristine.files.classification import is_generated
from pristine.imports.import_cache import stat_signature
from pristine.imports.repository.session import StatMap
from pristine.reports.findings import Finding, FindingKind, Severity
from pristine.reports.outcomes import (
    Checked,
    Outcome,
    Signature,
    Skipped,
    Unchecked,
    pending_worker_outcomes,
    worker_facts_session,
)
from pristine.services.grammars import SCRIPT_LANGUAGES
from pristine.services.isolated_inspection import default_jobs, inspect_in_workers

_DEFAULT_INSPECT: object = inspect_in_workers
SCRIPT_SUFFIXES = frozenset({".js", ".jsx", ".mjs", ".cjs", ".ts", ".tsx", ".mts", ".cts"})
WORKER_COMMAND = (sys.executable, "-m", "pristine.checks.core.readability.function_clones.worker")
SCRIPT_FILES_PER_WORKER = 140
BODY_FIELDS = 3
GENERATED_HEADER_BYTES = 8192
SYNTAX_RECOVERY_REASON = "clone extraction could not parse JS/TS without syntax recovery"
_PARSE_FAILURES = frozenset(
    f"could not parse as {language}: the parser recovered from a syntax error" for language in SCRIPT_LANGUAGES
)

type BodyRecord = tuple[int, str, str]
type ScriptResult = list[BodyRecord] | str
clone_outcomes_session = worker_facts_session


@dataclass(frozen=True)
class ScriptBody:
    path: str
    line: int
    name: str
    shape: str


def _decode_script(entry: list[object]) -> ScriptResult | None:
    if len(entry) != 1:
        return None
    records = entry[0]
    if isinstance(records, str) and records == SYNTAX_RECOVERY_REASON:
        return records
    if not isinstance(records, list):
        return None
    if not records:
        return []
    decoded: list[BodyRecord] = [
        (line, name, shape)
        for row in records
        if isinstance(row, list)
        and len(row) == BODY_FIELDS
        and type(line := row[0]) is int
        and isinstance(name := row[1], str)
        and isinstance(shape := row[2], str)
    ]
    return decoded if len(decoded) == len(records) else None


def _from_outcome(outcome: Checked) -> list[BodyRecord]:
    records = []
    for line, key in outcome.clone_blocks:
        shape, _, name = key.partition(":")
        records.append((line, name, shape))
    return records


def read_signature(path: str, outcome: Outcome) -> Signature | None:
    if isinstance(outcome, Checked) and outcome.reads is not None and (observed := outcome.reads.get(path)) is not None:
        return observed.signature
    return None


def _script_results(paths: list[str], stats: StatMap) -> dict[str, ScriptResult]:
    cache = ExtractionCache.open("clones-js-v1", stats)
    results: dict[str, ScriptResult] = {}
    pending: dict[str, Signature | None] = {}
    for path in paths:
        result, signature = (None, None) if cache is None else cache.lookup(path, _decode_script)
        if result is None:
            pending[path] = signature
        else:
            results[path] = result
    if not pending:
        return results
    jobs = min(default_jobs(), ceil(len(pending) / SCRIPT_FILES_PER_WORKER))
    for path, outcome in inspect_in_workers(list(pending), jobs, WORKER_COMMAND).items():
        if isinstance(outcome, Checked):
            recovery = outcome.findings and outcome.findings[0].message == SYNTAX_RECOVERY_REASON
            results[path] = SYNTAX_RECOVERY_REASON if recovery else _from_outcome(outcome)
        else:
            results[path] = outcome.reason
        if cache is not None and (sig := read_signature(path, outcome)) is not None and sig == pending[path]:
            cache.record(path, sig, results[path])
    if cache is not None:
        cache.save()
    return results


def _ordered_group(group: list[tuple[str, int, str]], shape: str) -> list[ScriptBody]:
    return [ScriptBody(path, line, name, shape) for path, line, name in sorted(group, key=itemgetter(0, 1))]


def _harvested_result(outcome: Outcome) -> ScriptResult | None:
    if isinstance(outcome, Checked):
        return _from_outcome(outcome) if outcome.clone_blocks else []
    return SYNTAX_RECOVERY_REASON if isinstance(outcome, Unchecked) and outcome.reason in _PARSE_FAILURES else None


def stat_signature_of(path: str, stats: StatMap) -> Signature | None:
    meta = stats.get(path)
    return None if meta is None else stat_signature(meta)


def has_generated_header(path: str, stats: StatMap) -> bool:
    signature = stat_signature_of(path, stats)
    if signature is None or (raw := _read_header(path, signature, GENERATED_HEADER_BYTES)) is None:
        return False
    if len(raw) < signature[2]:
        boundary = raw.rfind(b"\n")
        if boundary < 0:
            return False
        raw = raw[: boundary + 1]
    return is_generated(raw.decode(errors="replace"))


def _combined_results(paths: list[str], stats: StatMap) -> dict[str, ScriptResult]:
    if inspect_in_workers is not _DEFAULT_INSPECT:
        return _script_results(paths, stats)
    outcomes = pending_worker_outcomes()
    if outcomes is None or not outcomes:
        return _script_results(paths, stats)
    cache = ExtractionCache.open("clones-js-v1", stats)
    results, missing = dict[str, ScriptResult](), list[str]()
    for path in paths:
        outcome = outcomes.get(path)
        if isinstance(outcome, Skipped) and outcome.reason == "generated file" and has_generated_header(path, stats):
            continue
        if outcome is None or (harvested := _harvested_result(outcome)) is None:
            missing.append(path)
            continue
        results[path] = harvested
        if cache is not None and (sig := read_signature(path, outcome) or stat_signature_of(path, stats)) is not None:
            cache.record(path, sig, harvested)
    if cache is not None:
        cache.save()
    if missing:
        results.update(_script_results(missing, stats))
    return results


def script_groups(paths: list[str], stats: StatMap) -> tuple[list[list[ScriptBody]], list[Finding]]:
    if not paths:
        return [], []
    groups: dict[str, list[tuple[str, int, str]]] = defaultdict(list)
    failures: list[Finding] = []
    results = _combined_results(paths, stats)
    for path, result in sorted(results.items()):
        if isinstance(result, str):
            failures.append(Finding(path, 1, "STR-10", Severity.ERROR, result, FindingKind.VERIFICATION))
            continue
        for line, name, shape in result:
            groups[shape].append((path, line, name))
    repeated = [_ordered_group(group, shape) for shape, group in groups.items() if len(group) > 1]
    return repeated, failures
