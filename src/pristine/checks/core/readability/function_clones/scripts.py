import json
import sys
from collections import defaultdict
from dataclasses import dataclass
from math import ceil

from pristine.reports.findings import Finding, FindingKind, Severity
from pristine.reports.outcomes import Checked, Outcome
from pristine.services.isolated_inspection import default_jobs, inspect_in_workers
from pristine.services.outcome_cache import open_active_cache

SCRIPT_SUFFIXES = frozenset({".js", ".jsx", ".mjs", ".cjs", ".ts", ".tsx", ".mts", ".cts"})
WORKER_COMMAND = (sys.executable, "-m", "pristine.checks.core.readability.function_clones.worker")
SCRIPT_FILES_PER_WORKER = 140


@dataclass(frozen=True)
class ScriptBody:
    path: str
    line: int
    name: str
    shape: str


def _script_outcomes(paths: list[str]) -> dict[str, Outcome]:
    jobs = max(1, min(default_jobs(), ceil(len(paths) / SCRIPT_FILES_PER_WORKER)))
    cache = open_active_cache(WORKER_COMMAND)
    if cache is None:
        return inspect_in_workers(paths, jobs, WORKER_COMMAND)
    reused, unchecked = cache.lookup(paths)
    if not unchecked:
        return reused | dict(cache.recorded(iter(())))
    fresh = inspect_in_workers(unchecked, jobs, WORKER_COMMAND)
    return reused | dict(cache.recorded(iter(fresh.items())))


def script_groups(paths: list[str]) -> tuple[list[list[ScriptBody]], list[Finding]]:
    if not paths:
        return [], []
    groups: dict[str, list[ScriptBody]] = defaultdict(list)
    failures: list[Finding] = []
    for path, outcome in _script_outcomes(paths).items():
        if not isinstance(outcome, Checked):
            failures.append(Finding(path, 1, "STR-10", Severity.ERROR, outcome.reason, FindingKind.VERIFICATION))
            continue
        for record in outcome.findings:
            payload = json.loads(record.message)
            groups[payload["shape"]].append(ScriptBody(path, record.line, payload["name"], payload["shape"]))
    repeated = [sorted(group, key=lambda body: (body.path, body.line)) for group in groups.values() if len(group) > 1]
    return repeated, failures
