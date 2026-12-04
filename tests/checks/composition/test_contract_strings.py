from pathlib import Path

import pytest

from pristine.checks.composition.architecture.contract_strings import CHECK_ID, check_contract_strings
from pristine.reports.findings import Finding, Severity
from tests.conftest import run_git


def _check_tree(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, files: dict[str, str], subset: list[str] | None = None
) -> list[Finding]:
    tmp_path.mkdir(parents=True, exist_ok=True)
    monkeypatch.chdir(tmp_path)
    for rel, content in files.items():
        target = tmp_path / rel
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(content, encoding="utf-8")
    return check_contract_strings(sorted(files) if subset is None else subset)


def test_flags_duplicated_script_storage_api_query_key_and_event_literals(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    files = {
        "src/a.ts": (
            'const tok = localStorage.getItem("auth_token");\n'
            'const res = fetch("/api/users");\n'
            'const q = { queryKey: ["user-profile"] };\n'
            'bus.emit("order.created", { tok, res, q });\n'
        ),
        "src/b.tsx": (
            'sessionStorage.setItem("auth_token", "v");\n'
            'fetch("/api/users");\n'
            'const q = { queryKey: ["user-profile"] };\n'
            'bus.subscribe("order.created", () => {});\n'
        ),
    }
    findings = _check_tree(tmp_path, monkeypatch, files)
    assert len(findings) == 8
    assert all(f.check_id == CHECK_ID and f.severity == Severity.WARNING for f in findings)
    expected = {(p, ln) for p in ("src/a.ts", "src/b.tsx") for ln in (1, 2, 3, 4)}
    assert {(f.path, f.line) for f in findings} == expected
    assert any("contract literal 'auth_token' is hardcoded in 2 files" in f.message for f in findings)
    assert any("contract literal '/api/users' is hardcoded in 2 files" in f.message for f in findings)
    assert any("contract literal 'user-profile' is hardcoded in 2 files" in f.message for f in findings)
    assert any("contract literal 'order.created' is hardcoded in 2 files" in f.message for f in findings)


def test_flags_duplicated_python_route_and_event_literals(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    files = {
        "app/orders.py": (
            '@router.get("/v1/orders/{id}")\ndef get_order() -> None:\n    bus.publish("invoice.paid")\n'
        ),
        "app/billing.py": (
            '@app.post("/v1/orders/{id}")\ndef pay_order() -> None:\n    bus.subscribe("invoice.paid")\n'
        ),
    }
    findings = _check_tree(tmp_path, monkeypatch, files)
    assert [(f.path, f.line, f.severity) for f in findings] == [
        ("app/billing.py", 1, Severity.WARNING),
        ("app/billing.py", 3, Severity.WARNING),
        ("app/orders.py", 1, Severity.WARNING),
        ("app/orders.py", 3, Severity.WARNING),
    ]


def test_ignores_short_literals_comments_tests_constants_and_cross_language_pairs(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    files = {
        "src/constants.ts": 'export const k = localStorage.getItem("shared_key");\n',
        "src/endpoints.ts": 'export const r = fetch("/api/items");\n',
        "src/keys.ts": 'export const q = { queryKey: ["shared_key"] };\n',
        "src/single.ts": (
            'localStorage.getItem("abc");\n'
            'localStorage.getItem("only_here");\n'
            'localStorage.setItem("only_here", "1");\n'
            'fetch("/api/single");\n'
        ),
        "src/other.ts": (
            'localStorage.getItem("abc");\n// localStorage.getItem("only_here");\n/* fetch("/api/single"); */\n'
        ),
        "tests/a.test.ts": 'localStorage.getItem("only_here");\nfetch("/api/single");\n',
        "backend/routes.py": '@app.get("/api/single")\ndef single() -> None:\n    return None\n',
    }
    assert _check_tree(tmp_path, monkeypatch, files) == []


def test_subset_scan_in_git_repo_reports_only_checked_files(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    repo = tmp_path / "repo"
    repo.mkdir()
    run_git(repo, "init")
    files = {
        "src/a.ts": 'localStorage.getItem("session_id");\n',
        "src/b.ts": 'localStorage.removeItem("session_id");\n',
    }
    findings = _check_tree(repo, monkeypatch, files, subset=["src/a.ts"])
    assert [(f.path, f.line, f.severity) for f in findings] == [("src/a.ts", 1, Severity.WARNING)]
    assert "hardcoded in 2 files" in findings[0].message


def test_keys_contract_literals_by_kind_so_storage_and_query_keys_do_not_collide(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    files = {
        "src/a.ts": 'localStorage.getItem("user_session");\n',
        "src/b.ts": 'export const q = { queryKey: ["user_session"] };\n',
    }
    assert _check_tree(tmp_path, monkeypatch, files) == []
