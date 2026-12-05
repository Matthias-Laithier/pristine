import json
import sys
from collections import defaultdict
from dataclasses import dataclass
from math import ceil
from operator import itemgetter

from pristine.checks.core.readability.function_clones.extraction_cache import ExtractionCache
from pristine.imports.repository import StatMap
from pristine.reports.findings import Finding, FindingKind, Severity
from pristine.reports.outcomes import Checked, Outcome, Signature
from pristine.services.isolated_inspection import default_jobs, inspect_in_workers

SCRIPT_SUFFIXES = frozenset({".js", ".jsx", ".mjs", ".cjs", ".ts", ".tsx", ".mts", ".cts"})
WORKER_COMMAND = (sys.executable, "-m", "pristine.checks.core.readability.function_clones.worker")
SCRIPT_FILES_PER_WORKER = 140
BODY_FIELDS = 3
SYNTAX_RECOVERY_REASON = "clone extraction could not parse JS/TS without syntax recovery"

type BodyRecord = tuple[int, str, str]
type ScriptResult = list[BodyRecord] | str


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


def _from_outcome(outcome: Checked) -> ScriptResult:
    if any(record.message == SYNTAX_RECOVERY_REASON for record in outcome.findings):
        return SYNTAX_RECOVERY_REASON
    records = [(r.line, json.loads(r.message)) for r in outcome.findings]
    return [(line, record["name"], record["shape"]) for line, record in records]


def _read_signature(path: str, outcome: Outcome) -> Signature | None:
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
            results[path] = _from_outcome(outcome)
        else:
            results[path] = outcome.reason
        if cache is not None and (sig := _read_signature(path, outcome)) is not None and sig == pending[path]:
            cache.record(path, sig, results[path])
    if cache is not None:
        cache.save()
    return results


def _ordered_group(group: list[tuple[str, int, str]], shape: str) -> list[ScriptBody]:
    return [ScriptBody(path, line, name, shape) for path, line, name in sorted(group, key=itemgetter(0, 1))]


def script_groups(paths: list[str], stats: StatMap) -> tuple[list[list[ScriptBody]], list[Finding]]:
    if not paths:
        return [], []
    groups: dict[str, list[tuple[str, int, str]]] = defaultdict(list)
    failures: list[Finding] = []
    results = _script_results(paths, stats)
    for path, result in sorted(results.items()):
        if isinstance(result, str):
            failures.append(Finding(path, 1, "STR-10", Severity.ERROR, result, FindingKind.VERIFICATION))
            continue
        for line, name, shape in result:
            groups[shape].append((path, line, name))
    repeated = [_ordered_group(group, shape) for shape, group in groups.items() if len(group) > 1]
    return repeated, failures
