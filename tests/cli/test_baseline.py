import hashlib
import json
from pathlib import Path

import pytest

from pristine.cli.baseline import (
    BASELINE_CHECK_ID,
    BASELINE_VERSION,
    Baseline,
    BaselineEntry,
    apply_baseline,
    build_baseline,
    load_baseline,
    prune_baseline,
    write_baseline,
)
from pristine.reports.findings import Finding, FindingKind, Severity
from pristine.reports.report import Report

CORRUPT_BASELINES = [
    "{not valid json",
    "[]",
    json.dumps({"version": 2, "max_suppressions": 0, "findings": []}),
    json.dumps({"version": True, "max_suppressions": 0, "findings": []}),
    json.dumps({"version": 1, "max_suppressions": -1, "findings": []}),
    json.dumps({"version": 1, "max_suppressions": True, "findings": []}),
    json.dumps({"version": 1, "max_suppressions": 0, "findings": "bad"}),
    json.dumps({"version": 1, "max_suppressions": 0, "findings": [], "extra": 1}),
    json.dumps({"version": 1, "max_suppressions": 0, "findings": [BaselineEntry("", "STR-2", "file", 0).to_record()]}),
    json.dumps(
        {"version": 1, "max_suppressions": 0, "findings": [BaselineEntry("a.py", "STR-2", "file", -1).to_record()]}
    ),
    json.dumps(
        {
            "version": 1,
            "max_suppressions": 0,
            "findings": [BaselineEntry("a.py", "STR-2", "file", 0).to_record()] * 2,
        }
    ),
]


def _report(findings: list[Finding], *, suppressed: int = 0) -> Report:
    return Report(findings=findings, unchecked={}, skipped={}, checked_files=1, missing=(), suppressed=suppressed)


def _digest(line: str) -> str:
    return hashlib.sha256(line.strip().encode("utf-8")).hexdigest()[:12]


def test_build_write_and_load_baseline_round_trip(tmp_path: Path) -> None:
    source = tmp_path / "sample.py"
    source.write_text("# first\n# first\nvalue = 1\n", encoding="utf-8")
    findings = [
        Finding(str(source), 1, "STR-1", Severity.ERROR, "file too long"),
        Finding(str(source), 1, "STR-4", Severity.ERROR, "comment one"),
        Finding(str(source), 2, "STR-4", Severity.ERROR, "comment two"),
        Finding(str(source), 1, "PROJ-3", Severity.WARNING, "probe failed", FindingKind.VERIFICATION),
    ]
    report = _report(findings, suppressed=2)
    expected_hash = _digest("# first")
    expected_entries = (
        BaselineEntry(str(source), "STR-1", "file", 0),
        BaselineEntry(str(source), "STR-4", expected_hash, 0),
        BaselineEntry(str(source), "STR-4", expected_hash, 1),
    )

    assert build_baseline(report) == {
        "version": BASELINE_VERSION,
        "max_suppressions": 2,
        "findings": [entry.to_record() for entry in expected_entries],
    }

    target = tmp_path / ".pristine-baseline.json"
    write_baseline(report, target)
    loaded, error = load_baseline(target)
    assert error is None
    assert loaded == Baseline(version=BASELINE_VERSION, max_suppressions=2, findings=expected_entries)


@pytest.mark.parametrize("raw_content", CORRUPT_BASELINES)
def test_load_baseline_rejects_corrupt_or_invalid_schema(tmp_path: Path, raw_content: str) -> None:
    target = tmp_path / ".pristine-baseline.json"
    target.write_text(raw_content, encoding="utf-8")
    loaded, error = load_baseline(target)
    assert loaded is None
    assert isinstance(error, str) and len(error) > 0


def test_load_baseline_reports_missing_file(tmp_path: Path) -> None:
    loaded, error = load_baseline(tmp_path / "missing.json")
    assert loaded is None
    assert isinstance(error, str) and "could not read baseline" in error


def test_apply_baseline_survives_shifted_lines_and_keeps_new_and_verification_findings(tmp_path: Path) -> None:
    source = tmp_path / "module.py"
    source.write_text("def compute_total():\n    return 1\n", encoding="utf-8")
    initial_finding = Finding(str(source), 1, "STR-2", Severity.ERROR, "long function")
    target = tmp_path / ".pristine-baseline.json"
    write_baseline(_report([initial_finding], suppressed=1), target)
    baseline, error = load_baseline(target)
    assert error is None and baseline is not None

    source.write_text("x = 1\ny = 2\nz = 3\n    def compute_total():\n    return 1\n# new\n", encoding="utf-8")
    shifted_finding = Finding(str(source), 4, "STR-2", Severity.ERROR, "long function")
    new_finding = Finding(str(source), 6, "STR-4", Severity.ERROR, "comment")
    verification = Finding(str(source), 1, "PROJ-3", Severity.WARNING, "probe failed", FindingKind.VERIFICATION)

    filtered, resolved = apply_baseline(_report([shifted_finding, new_finding, verification], suppressed=1), baseline)
    assert resolved == 0
    assert filtered.findings == [new_finding, verification]


def test_apply_baseline_keeps_verification_even_if_matching_entry_in_baseline(tmp_path: Path) -> None:
    source = tmp_path / "verify.py"
    source.write_text("value = 1\n", encoding="utf-8")
    baseline = Baseline(
        version=BASELINE_VERSION,
        max_suppressions=0,
        findings=(BaselineEntry(str(source), "PROJ-3", "file", 0),),
    )
    verification = Finding(str(source), 1, "PROJ-3", Severity.WARNING, "probe unavailable", FindingKind.VERIFICATION)

    filtered, resolved = apply_baseline(_report([verification]), baseline)
    assert filtered.findings == [verification]
    assert resolved == 1


def test_apply_baseline_triggers_suppression_creep_error(tmp_path: Path) -> None:
    source = tmp_path / "clean.py"
    source.write_text("value = 1\n", encoding="utf-8")
    baseline = Baseline(version=BASELINE_VERSION, max_suppressions=2, findings=())

    same_report, _ = apply_baseline(_report([], suppressed=2), baseline)
    assert same_report.findings == []

    crept_report, resolved = apply_baseline(_report([], suppressed=4), baseline)
    assert resolved == 0
    assert len(crept_report.findings) == 1
    creep = crept_report.findings[0]
    assert (creep.path, creep.line, creep.check_id, creep.severity, creep.kind) == (
        ".",
        1,
        BASELINE_CHECK_ID,
        Severity.ERROR,
        FindingKind.CODE,
    )
    assert "from 2 to 4" in creep.message
    assert "# pristine: ignore" in creep.message


def test_prune_baseline_ratchets_findings_and_max_suppressions_monotonically(tmp_path: Path) -> None:
    source = tmp_path / "ratchet.py"
    source.write_text("# alpha\n# beta\n# gamma\n", encoding="utf-8")
    alpha = Finding(str(source), 1, "STR-4", Severity.ERROR, "alpha")
    beta = Finding(str(source), 2, "STR-4", Severity.ERROR, "beta")
    gamma = Finding(str(source), 3, "STR-4", Severity.ERROR, "gamma")
    target = tmp_path / ".pristine-baseline.json"
    write_baseline(_report([alpha, beta], suppressed=3), target)
    baseline, error = load_baseline(target)
    assert error is None and baseline is not None

    pruned = prune_baseline(_report([alpha, gamma], suppressed=1), baseline, target)
    assert pruned == 1

    ratcheted, error = load_baseline(target)
    assert error is None and ratcheted is not None
    assert ratcheted.max_suppressions == 1
    assert ratcheted.findings == (BaselineEntry(str(source), "STR-4", _digest("# alpha"), 0),)

    pruned_again = prune_baseline(_report([alpha], suppressed=5), ratcheted, target)
    assert pruned_again == 0
    after_increase, error = load_baseline(target)
    assert error is None and after_increase is not None
    assert after_increase.max_suppressions == 1
