from pathlib import Path

import pytest

from pristine.checks.core.placement.feature_cohesion import check_feature_cohesion
from tests.conftest import RunPristine, rule_findings, run_git


def test_flags_two_disconnected_feature_clusters_as_warning(run_pristine: RunPristine) -> None:
    files = {
        "app/__init__.py": "from app.auth_routes import login\nfrom app.billing_routes import charge\n__all__ = ['login', 'charge']\n",
        "app/auth_service.py": "def verify() -> bool:\n    return True\n",
        "app/auth_routes.py": "from app.auth_service import verify\ndef login() -> bool:\n    return verify()\n",
        "app/billing_service.py": "def debit() -> int:\n    return 1\n",
        "app/billing_routes.py": "from app.billing_service import debit\ndef charge() -> int:\n    return debit()\n",
    }
    exit_code, report = run_pristine(files)
    assert exit_code == 0
    assert rule_findings(report, "STR-12") == [(1, "warning")]


def test_flags_three_disconnected_feature_clusters_as_error(run_pristine: RunPristine) -> None:
    files = {
        "src/authApi.ts": "export const auth = 1;\n",
        "src/authView.ts": "import { auth } from './authApi';\nexport const viewA = auth;\n",
        "src/billApi.ts": "export const bill = 2;\n",
        "src/billView.ts": "import { bill } from './billApi';\nexport const viewB = bill;\n",
        "src/cartApi.ts": "export const cart = 3;\n",
        "src/cartView.ts": "import { cart } from './cartApi';\nexport const viewC = cart;\n",
    }
    exit_code, report = run_pristine(files)
    assert exit_code == 1
    assert rule_findings(report, "STR-12") == [(1, "error")]


def test_allows_single_cohesive_feature_and_orchestrator_init(run_pristine: RunPristine) -> None:
    files = {
        "feature/orchestrator.py": (
            "from feature.alpha import run_a\n"
            "from feature.beta import run_b\n"
            "def run_feature() -> int:\n"
            "    return run_a() + run_b()\n"
        ),
        "feature/alpha.py": "from feature.alpha_helper import one\ndef run_a() -> int:\n    return one()\n",
        "feature/alpha_helper.py": "def one() -> int:\n    return 1\n",
        "feature/beta.py": "from feature.beta_helper import two\ndef run_b() -> int:\n    return two()\n",
        "feature/beta_helper.py": "def two() -> int:\n    return 2\n",
    }
    exit_code, report = run_pristine(files)
    assert exit_code == 0
    assert rule_findings(report, "STR-12") == []


def test_allows_root_files_connected_transitively_through_subdirectories(run_pristine: RunPristine) -> None:
    files = {
        "src/main.ts": "import { app } from './app';\nexport const start = app;\n",
        "src/app.ts": "import { home } from './pages/home';\nexport const app = home;\n",
        "src/pages/home.ts": "import { fetchData } from '../api';\nexport const home = fetchData;\n",
        "src/api.ts": "import { parseItem } from './parser';\nexport const fetchData = parseItem;\n",
        "src/parser.ts": "export const parseItem = 1;\n",
    }
    exit_code, report = run_pristine(files)
    assert exit_code == 0
    assert rule_findings(report, "STR-12") == []


def test_subset_scan_never_leaks_findings_to_unchecked_files(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    repo = tmp_path / "repo"
    repo.mkdir()
    run_git(repo, "init")
    files = {
        "app/__init__.py": "from app.auth_routes import login\n__all__ = ['login']\n",
        "app/auth_service.py": "def verify() -> bool:\n    return True\n",
        "app/auth_routes.py": "from app.auth_service import verify\ndef login() -> bool:\n    return verify()\n",
        "app/billing_service.py": "def debit() -> int:\n    return 1\n",
        "app/billing_routes.py": "from app.billing_service import debit\ndef charge() -> int:\n    return debit()\n",
        "app/test_app.py": "def test_ok() -> None:\n    assert True\n",
    }
    for rel, content in files.items():
        target = repo / rel
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(content, encoding="utf-8")
    monkeypatch.chdir(repo)
    assert check_feature_cohesion(["app/__init__.py"]) == []
    assert check_feature_cohesion(["app/test_app.py"]) == []
    findings = check_feature_cohesion(["app/billing_routes.py"])
    assert [(f.path, f.check_id) for f in findings] == [("app/billing_routes.py", "STR-12")]


def test_shared_downstream_subdir_helper_does_not_falsely_merge_clusters(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    files = {
        "src/sub/util.ts": "export const util = 1;\n",
        "src/authApi.ts": "import { util } from './sub/util';\nexport const auth = util;\n",
        "src/authView.ts": "import { auth } from './authApi';\nexport const viewA = auth;\n",
        "src/billApi.ts": "import { util } from './sub/util';\nexport const bill = util;\n",
        "src/billView.ts": "import { bill } from './billApi';\nexport const viewB = bill;\n",
    }
    for rel, content in files.items():
        target = tmp_path / rel
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(content, encoding="utf-8")
    monkeypatch.chdir(tmp_path)
    findings = check_feature_cohesion(sorted(files))
    assert [(f.path, f.check_id) for f in findings] == [("src/authApi.ts", "STR-12")]
