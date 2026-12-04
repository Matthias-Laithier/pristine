from pathlib import Path

from pristine.project.inspection import inspect_project
from tests.project.conftest import RunProject, rule_findings


def test_warns_on_stale_contract_globs(run_project: RunProject) -> None:
    files = {
        "pristine.toml": (
            'isolated = ["src/features/*", "src/missing_features/*"]\n'
            "\n"
            "[[boundaries]]\n"
            'from = "src/domain/**"\n'
            'forbid = ["src/web/**", "src/ghost/**"]\n'
            "\n"
            "[[ownership]]\n"
            'only_in = ["src/db/**", "src/nowhere/**"]\n'
            'imports = ["sqlite3"]\n'
        ),
        "src/features/auth/login.py": "VALUE = 1\n",
        "src/domain/order.py": "VALUE = 1\n",
        "src/web/view.py": "VALUE = 1\n",
        "src/db/repo.py": "VALUE = 1\n",
    }
    _, report = run_project(files)
    warnings = [(sev, msg) for sev, msg, _ in rule_findings(report, "PROJ-3") if sev == "warning"]
    assert warnings == [
        ("warning", "stale contract glob 'src/ghost/**' in boundaries.forbid matches no files in the repository"),
        ("warning", "stale contract glob 'src/missing_features/*' in isolated matches no files in the repository"),
        ("warning", "stale contract glob 'src/nowhere/**' in ownership.only_in matches no files in the repository"),
    ]


def test_matching_contract_globs_produce_no_stale_warnings(run_project: RunProject) -> None:
    files = {
        "pristine.toml": (
            'isolated = ["src/features/*"]\n'
            "[[boundaries]]\n"
            'from = "src/domain/**"\n'
            'forbid = ["src/web/**"]\n'
            "[[ownership]]\n"
            'only_in = ["src/db/**"]\n'
            'imports = ["sqlite3"]\n'
        ),
        "src/features/auth/login.py": "VALUE = 1\n",
        "src/domain/order.py": "VALUE = 1\n",
        "src/web/view.py": "VALUE = 1\n",
        "src/db/repo.py": "VALUE = 1\n",
    }
    _, report = run_project(files)
    warnings = [msg for sev, msg, _ in rule_findings(report, "PROJ-3") if sev == "warning"]
    assert warnings == []


def test_empty_directory_does_not_report_stale_globs(tmp_path: Path) -> None:
    report = inspect_project(tmp_path)
    assert not [finding for finding in report.findings if finding.check_id == "PROJ-3" and "stale" in finding.message]
