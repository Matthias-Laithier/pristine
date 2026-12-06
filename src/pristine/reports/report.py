from collections import Counter
from collections.abc import Sequence
from dataclasses import dataclass, field
from operator import itemgetter

from pristine.reports.findings import Finding, FindingKind, Severity
from pristine.reports.outcomes import Checked, Outcome, Unchecked, Unsupported
from pristine.reports.triage import FileTriage

_CHECK_OF = itemgetter(2)
_LINE_CHECK = itemgetter(1, 2)


@dataclass(frozen=True, slots=True)
class Report:
    findings: list[Finding]
    unchecked: dict[str, str]
    skipped: dict[str, str]
    checked_files: int
    missing: tuple[str, ...]
    unsupported: dict[str, str] = field(default_factory=dict)
    suppressed: int = 0

    def count(self, severity: Severity) -> int:
        return sum(1 for finding in self.findings if finding[3] is severity)

    def by_check(self) -> dict[str, int]:
        return ordered_checks(Counter(map(_CHECK_OF, self.findings)))

    def totals(self) -> ReportTotals:
        errors = warnings = 0
        verification = self.unchecked_failures
        counts: dict[str, int] = {}
        error, gap = Severity.ERROR, FindingKind.VERIFICATION
        counts_get = counts.get
        for _, _, check, severity, _, kind in self.findings:
            if severity is error:
                errors += 1
            else:
                warnings += 1
            if kind is gap:
                verification += 1
            counts[check] = counts_get(check, 0) + 1
        return ReportTotals(errors, warnings, verification, ordered_checks(counts))

    @property
    def unchecked_failures(self) -> int:
        return len(self.unchecked) - len(self.unsupported)

    @property
    def verification_failures(self) -> int:
        gap = FindingKind.VERIFICATION
        verification_findings = sum(1 for finding in self.findings if finding[5] is gap)
        return self.unchecked_failures + verification_findings

    @property
    def verification_failed(self) -> bool:
        if self.unchecked_failures:
            return True
        gap = FindingKind.VERIFICATION
        return any(finding[5] is gap for finding in self.findings)

    def __post_init__(self) -> None:
        if self.unsupported and not self.unsupported.items() <= self.unchecked.items():
            raise ValueError("every unsupported path must also be unchecked")


@dataclass(frozen=True, slots=True)
class ReportTotals:
    errors: int
    warnings: int
    verification_failures: int
    by_check: dict[str, int]


def ordered_checks(counts: dict[str, int]) -> dict[str, int]:
    return dict(sorted(counts.items(), key=lambda item: (-item[1], item[0])))


def totals_from_triage(report: Report, files: Sequence[FileTriage]) -> ReportTotals:
    errors = warnings = verification = 0
    counts: dict[str, int] = {}
    counts_get = counts.get
    for file in files:
        errors += file.errors
        warnings += len(file.findings) - file.errors
        for cid, count in file.fix_counts.items():
            counts[cid] = counts_get(cid, 0) + count
        for cid, count in file.verify_counts.items():
            verification += count
            counts[cid] = counts_get(cid, 0) + count
    return ReportTotals(errors, warnings, report.unchecked_failures + verification, ordered_checks(counts))


def _append_findings(by_path: dict[str, list[Finding]], items: list[Finding]) -> None:
    for item in items:
        path = item[0]
        bucket = by_path.get(path)
        if bucket is None:
            by_path[path] = [item]
        else:
            bucket.append(item)


def _bucket_checked(by_path: dict[str, list[Finding]], path: str, items: list[Finding]) -> None:
    if not items:
        return
    if path in by_path:
        _append_findings(by_path, items)
        return
    for item in items:
        if item[0] != path:
            _append_findings(by_path, items)
            return
    by_path[path] = list(items)


def _merge_sorted_buckets(by_path: dict[str, list[Finding]]) -> list[Finding]:
    findings: list[Finding] = []
    extend = findings.extend
    key = _LINE_CHECK
    for path in sorted(by_path):
        bucket = by_path[path]
        if len(bucket) > 1:
            bucket.sort(key=key)
        extend(bucket)
    return findings


def build_report(outcomes: dict[str, Outcome], path_findings: list[Finding], missing: tuple[str, ...] = ()) -> Report:
    by_path: dict[str, list[Finding]] = {}
    unchecked: dict[str, str] = {}
    unsupported: dict[str, str] = {}
    skipped: dict[str, str] = {}
    suppressed = 0
    for path, outcome in outcomes.items():
        if isinstance(outcome, Checked):
            suppressed += outcome.suppressed
            _bucket_checked(by_path, path, outcome.findings)
        elif isinstance(outcome, Unsupported):
            unchecked[path] = outcome.reason
            unsupported[path] = outcome.reason
        elif isinstance(outcome, Unchecked):
            unchecked[path] = outcome.reason
        else:
            skipped[path] = outcome.reason
    if path_findings:
        _append_findings(by_path, path_findings)
    findings = _merge_sorted_buckets(by_path)
    checked_files = len(outcomes) - len(unchecked) - len(skipped)
    return Report(
        findings,
        dict(sorted(unchecked.items())),
        dict(sorted(skipped.items())),
        checked_files,
        missing,
        dict(sorted(unsupported.items())),
        suppressed,
    )
