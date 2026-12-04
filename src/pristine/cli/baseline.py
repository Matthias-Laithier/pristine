import hashlib
import json
from collections import Counter
from dataclasses import dataclass, replace
from pathlib import Path
from typing import TypeGuard

from pristine.reports.findings import Finding, FindingKind, Severity
from pristine.reports.report import Report

__all__ = [
    "BASELINE_CHECK_ID",
    "BASELINE_VERSION",
    "Baseline",
    "BaselineEntry",
    "apply_baseline",
    "build_baseline",
    "load_baseline",
    "prune_baseline",
    "write_baseline",
]

BASELINE_VERSION = 1
BASELINE_CHECK_ID = "BASELINE"
FILE_HASH = "file"
HASH_LENGTH = 12
TOP_KEYS = frozenset({"version", "max_suppressions", "findings"})
ENTRY_KEYS = frozenset({"path", "check_id", "line_hash", "occurrence"})
FILE_LEVEL_CHECKS = frozenset({"STR-1", "STR-7", "STR-9", "STR-12", "SAFE-12", "PROJ-1", "PROJ-3", "PROJ-4"})


@dataclass(frozen=True)
class BaselineEntry:
    path: str
    check_id: str
    line_hash: str
    occurrence: int

    def to_record(self) -> dict[str, object]:
        return {
            "path": self.path,
            "check_id": self.check_id,
            "line_hash": self.line_hash,
            "occurrence": self.occurrence,
        }


@dataclass(frozen=True)
class Baseline:
    version: int
    max_suppressions: int
    findings: tuple[BaselineEntry, ...]


def _read_lines(path: str, cache: dict[str, list[str]]) -> list[str]:
    if path not in cache:
        try:
            cache[path] = Path(path).read_text(encoding="utf-8", errors="replace").splitlines()
        except OSError:
            cache[path] = []
    return cache[path]


def _line_hash(finding: Finding, cache: dict[str, list[str]]) -> str:
    if finding.line <= 0 or (finding.line == 1 and finding.check_id in FILE_LEVEL_CHECKS):
        return FILE_HASH
    lines = _read_lines(finding.path, cache)
    if 1 <= finding.line <= len(lines):
        return hashlib.sha256(lines[finding.line - 1].strip().encode("utf-8")).hexdigest()[:HASH_LENGTH]
    return FILE_HASH


def _fingerprint_findings(findings: list[Finding]) -> list[tuple[Finding, BaselineEntry | None]]:
    line_cache: dict[str, list[str]] = {}
    occurrences: Counter[tuple[str, str, str]] = Counter()
    tagged: list[tuple[Finding, BaselineEntry | None]] = []
    for finding in findings:
        if finding.kind is FindingKind.VERIFICATION or finding.check_id == BASELINE_CHECK_ID:
            tagged.append((finding, None))
            continue
        digest = _line_hash(finding, line_cache)
        key = (finding.path, finding.check_id, digest)
        entry = BaselineEntry(finding.path, finding.check_id, digest, occurrences[key])
        occurrences[key] += 1
        tagged.append((finding, entry))
    return tagged


def _serialize_baseline(max_suppressions: int, entries: list[BaselineEntry]) -> dict[str, object]:
    ordered = sorted(entries, key=lambda entry: (entry.path, entry.check_id, entry.line_hash, entry.occurrence))
    return {
        "version": BASELINE_VERSION,
        "max_suppressions": max_suppressions,
        "findings": [entry.to_record() for entry in ordered],
    }


def _decode_json(target: Path) -> tuple[object | None, str | None]:
    try:
        raw = target.read_text(encoding="utf-8")
    except (OSError, UnicodeDecodeError) as error:
        return None, f"could not read baseline {target}: {error}"
    try:
        return json.loads(raw), None
    except (json.JSONDecodeError, RecursionError) as error:
        return None, f"invalid JSON in baseline {target}: {error}"


def _is_non_negative_int(value: object) -> TypeGuard[int]:
    return isinstance(value, int) and not isinstance(value, bool) and value >= 0


def _is_non_empty_str(value: object) -> TypeGuard[str]:
    return isinstance(value, str) and bool(value)


def _parse_entry(raw: object, index: int) -> tuple[BaselineEntry | None, str | None]:
    if not isinstance(raw, dict) or set(raw.keys()) != ENTRY_KEYS:
        return None, f"baseline finding {index} must be an object with keys {sorted(ENTRY_KEYS)}"
    path, check_id, line_hash, occurrence = raw["path"], raw["check_id"], raw["line_hash"], raw["occurrence"]
    if not (_is_non_empty_str(path) and _is_non_empty_str(check_id) and _is_non_empty_str(line_hash)):
        return None, f"baseline finding {index} has invalid string field"
    if not _is_non_negative_int(occurrence):
        return None, f"baseline finding {index} occurrence must be a non-negative integer"
    return BaselineEntry(path, check_id, line_hash, occurrence), None


def _parse_entries(raw_findings: list[object]) -> tuple[tuple[BaselineEntry, ...] | None, str | None]:
    entries: list[BaselineEntry] = []
    seen: set[BaselineEntry] = set()
    for index, raw in enumerate(raw_findings):
        entry, error = _parse_entry(raw, index)
        if error is not None or entry is None:
            return None, error
        if entry in seen:
            return None, f"duplicate baseline finding at index {index}"
        seen.add(entry)
        entries.append(entry)
    return tuple(entries), None


def _parse_baseline(payload: object) -> tuple[Baseline | None, str | None]:
    if not isinstance(payload, dict) or set(payload.keys()) != TOP_KEYS:
        return None, f"baseline must be a JSON object with keys {sorted(TOP_KEYS)}"
    version, max_suppressions, raw_findings = payload["version"], payload["max_suppressions"], payload["findings"]
    if isinstance(version, bool) or version != BASELINE_VERSION:
        return None, f"unsupported baseline version: {version!r}"
    if not _is_non_negative_int(max_suppressions):
        return None, "baseline max_suppressions must be a non-negative integer"
    if not isinstance(raw_findings, list):
        return None, "baseline findings must be a JSON array"
    entries, error = _parse_entries(raw_findings)
    if error is not None or entries is None:
        return None, error
    return Baseline(BASELINE_VERSION, max_suppressions, entries), None


def build_baseline(report: Report) -> dict[str, object]:
    entries = [entry for _, entry in _fingerprint_findings(report.findings) if entry is not None]
    return _serialize_baseline(report.suppressed, entries)


def write_baseline(report: Report, target: Path) -> None:
    target.write_text(json.dumps(build_baseline(report), indent=2) + "\n", encoding="utf-8")


def load_baseline(target: Path) -> tuple[Baseline | None, str | None]:
    payload, error = _decode_json(target)
    return (None, error) if error is not None else _parse_baseline(payload)


def apply_baseline(report: Report, baseline: Baseline) -> tuple[Report, int]:
    baseline_set = set(baseline.findings)
    matched: set[BaselineEntry] = set()
    kept: list[Finding] = []
    for finding, entry in _fingerprint_findings(report.findings):
        if entry is not None and entry in baseline_set:
            matched.add(entry)
        else:
            kept.append(finding)
    if report.suppressed > baseline.max_suppressions:
        message = (
            f"suppression count increased from {baseline.max_suppressions} to {report.suppressed}; "
            "fix the underlying findings instead of adding '# pristine: ignore'"
        )
        kept.append(Finding(".", 1, BASELINE_CHECK_ID, Severity.ERROR, message))
    return replace(report, findings=kept), len(baseline_set - matched)


def prune_baseline(report: Report, baseline: Baseline, target: Path) -> int:
    current = {entry for _, entry in _fingerprint_findings(report.findings) if entry is not None}
    kept = [entry for entry in baseline.findings if entry in current]
    document = _serialize_baseline(min(baseline.max_suppressions, report.suppressed), kept)
    target.write_text(json.dumps(document, indent=2) + "\n", encoding="utf-8")
    return len(baseline.findings) - len(kept)
