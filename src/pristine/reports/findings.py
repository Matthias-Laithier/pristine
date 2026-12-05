from dataclasses import dataclass
from enum import StrEnum


class Severity(StrEnum):
    ERROR = "error"
    WARNING = "warning"


class FindingKind(StrEnum):
    CODE = "code"
    VERIFICATION = "verification"


@dataclass(frozen=True, slots=True)
class Finding:
    path: str
    line: int
    check_id: str
    severity: Severity
    message: str
    kind: FindingKind = FindingKind.CODE

    @staticmethod
    def from_fields(
        path: str, line: int, check_id: str, severity: Severity, message: str, kind: FindingKind
    ) -> Finding:
        finding = object.__new__(Finding)
        _SET_PATH(finding, path)
        _SET_LINE(finding, line)
        _SET_CHECK(finding, check_id)
        _SET_SEVERITY(finding, severity)
        _SET_MESSAGE(finding, message)
        _SET_KIND(finding, kind)
        return finding


_SET_PATH = vars(Finding)["path"].__set__
_SET_LINE = vars(Finding)["line"].__set__
_SET_CHECK = vars(Finding)["check_id"].__set__
_SET_SEVERITY = vars(Finding)["severity"].__set__
_SET_MESSAGE = vars(Finding)["message"].__set__
_SET_KIND = vars(Finding)["kind"].__set__


def finding_record(finding: Finding) -> dict[str, object]:
    record: dict[str, object] = {
        "path": finding.path,
        "line": finding.line,
        "check_id": finding.check_id,
        "severity": finding.severity,
        "message": finding.message,
    }
    if finding.kind is not FindingKind.CODE:
        record["kind"] = finding.kind
    return record


@dataclass(frozen=True, slots=True)
class Limit:
    target: int
    hard: int

    def severity_for(self, measured: int) -> Severity | None:
        if measured > self.hard:
            return Severity.ERROR
        if measured > self.target:
            return Severity.WARNING
        return None

    def describe(self) -> str:
        return f"target {self.target}, hard limit {self.hard}"
