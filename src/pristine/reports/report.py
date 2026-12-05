from collections import Counter
from dataclasses import dataclass, field
from operator import attrgetter

from pristine.reports.findings import Finding, FindingKind, Severity
from pristine.reports.outcomes import Checked, Outcome, Unchecked, Unsupported

_FINDING_ORDER = attrgetter("path", "line", "check_id")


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
        return sum(1 for finding in self.findings if finding.severity is severity)

    def by_check(self) -> dict[str, int]:
        return _ordered_checks(Counter(finding.check_id for finding in self.findings))

    def totals(self) -> ReportTotals:
        errors = warnings = 0
        verification = self._unchecked_failures()
        counts: dict[str, int] = {}
        error, warning, gap = Severity.ERROR, Severity.WARNING, FindingKind.VERIFICATION
        for finding in self.findings:
            if finding.severity is error:
                errors += 1
            if finding.severity is warning:
                warnings += 1
            if finding.kind is gap:
                verification += 1
            check = finding.check_id
            counts[check] = counts.get(check, 0) + 1
        return ReportTotals(errors, warnings, verification, _ordered_checks(counts))

    @property
    def verification_failures(self) -> int:
        verification_findings = sum(finding.kind is FindingKind.VERIFICATION for finding in self.findings)
        return self._unchecked_failures() + verification_findings

    def _unchecked_failures(self) -> int:
        return sum(path not in self.unsupported for path in self.unchecked)

    @property
    def verification_failed(self) -> bool:
        return bool(self.verification_failures)

    def __post_init__(self) -> None:
        if self.unsupported and not self.unsupported.items() <= self.unchecked.items():
            raise ValueError("every unsupported path must also be unchecked")


@dataclass(frozen=True, slots=True)
class ReportTotals:
    errors: int
    warnings: int
    verification_failures: int
    by_check: dict[str, int]


def _ordered_checks(counts: dict[str, int]) -> dict[str, int]:
    return dict(sorted(counts.items(), key=lambda item: (-item[1], item[0])))


def build_report(outcomes: dict[str, Outcome], path_findings: list[Finding], missing: tuple[str, ...] = ()) -> Report:
    findings: list[Finding] = []
    unchecked: dict[str, str] = {}
    unsupported: dict[str, str] = {}
    skipped: dict[str, str] = {}
    suppressed = 0
    for path, outcome in outcomes.items():
        if isinstance(outcome, Checked):
            findings.extend(outcome.findings)
            suppressed += outcome.suppressed
        elif isinstance(outcome, Unsupported):
            unchecked[path] = outcome.reason
            unsupported[path] = outcome.reason
        elif isinstance(outcome, Unchecked):
            unchecked[path] = outcome.reason
        else:
            skipped[path] = outcome.reason
    findings.extend(path_findings)
    findings.sort(key=_FINDING_ORDER)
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
