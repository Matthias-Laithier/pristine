from tests.conftest import RunPristine, rule_findings

ANY_FIXTURE = "from typing import Any\n"


def test_python_ignore_comment_does_not_suppress_findings_and_is_flagged(run_pristine: RunPristine) -> None:
    source = f"{ANY_FIXTURE}# pristine: ignore\ndef total(invoice: Any) -> int:  # pristine: ignore\n    return 1\n"
    exit_code, report = run_pristine({"billing.py": source})
    assert exit_code == 1
    assert rule_findings(report, "SAFE-14") == [(3, "error")]
    assert rule_findings(report, "STR-4") == [(2, "error"), (3, "error")]


def test_script_ignore_comment_does_not_suppress_findings_and_is_flagged(run_pristine: RunPristine) -> None:
    source = "// pristine: ignore\nconst invoice: any = 1; // pristine: ignore\n"
    exit_code, report = run_pristine({"billing.ts": source})
    assert exit_code == 1
    assert rule_findings(report, "SAFE-14") == [(2, "error")]
    assert rule_findings(report, "STR-4") == [(1, "error"), (2, "error")]
