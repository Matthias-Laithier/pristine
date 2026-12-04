from collections import Counter
from dataclasses import dataclass, field

from pristine.reports.findings import Finding, FindingKind, Severity
from pristine.reports.outcomes import Checked, Outcome, Unchecked, Unsupported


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
        counts = Counter(finding.check_id for finding in self.findings)
        return dict(sorted(counts.items(), key=lambda item: (-item[1], item[0])))

    @property
    def verification_failures(self) -> int:
        genuine_unchecked = sum(path not in self.unsupported for path in self.unchecked)
        verification_findings = sum(finding.kind is FindingKind.VERIFICATION for finding in self.findings)
        return genuine_unchecked + verification_findings

    @property
    def verification_failed(self) -> bool:
        return bool(self.verification_failures)

    def __post_init__(self) -> None:
        if self.unsupported and not self.unsupported.items() <= self.unchecked.items():
            raise ValueError("every unsupported path must also be unchecked")


def build_report(outcomes: dict[str, Outcome], path_findings: list[Finding], missing: tuple[str, ...] = ()) -> Report:
    findings: list[Finding] = []
    unchecked: dict[str, str] = {}
    unsupported: dict[str, str] = {}
    skipped: dict[str, str] = {}
    suppressed = 0
    for path, outcome in sorted(outcomes.items()):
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
    findings.sort(key=lambda finding: (finding.path, finding.line, finding.check_id))
    checked_files = len(outcomes) - len(unchecked) - len(skipped)
    return Report(findings, unchecked, skipped, checked_files, missing, unsupported, suppressed)
