from pathlib import Path

import pytest

from pristine.checks.composition.directory_direction import check_directory_direction
from tests.conftest import RunPristine, rule_findings, run_git


def test_flags_bidirectional_directory_imports_without_file_cycle(run_pristine: RunPristine) -> None:
    files = {
        "pkg/__init__.py": "",
        "pkg/auth/__init__.py": "",
        "pkg/auth/service.py": "from pkg.billing.models import Invoice\ndef read_invoice() -> type[Invoice]:\n    return Invoice\n",
        "pkg/auth/models.py": "class User:\n    pass\n",
        "pkg/billing/__init__.py": "",
        "pkg/billing/service.py": "from pkg.auth.models import User\ndef read_user() -> type[User]:\n    return User\n",
        "pkg/billing/models.py": "class Invoice:\n    pass\n",
    }
    exit_code, report = run_pristine(files)
    assert exit_code == 1
    assert rule_findings(report, "DEP-3") == []
    assert len(rule_findings(report, "DEP-6")) == 1


def test_flags_typescript_three_way_directory_cycle(run_pristine: RunPristine) -> None:
    files = {
        "src/api/route.ts": "import { handle } from '../services/order';\nexport const route = handle;\n",
        "src/services/order.ts": "import { Order } from '../domain/order';\nexport const handle = () => Order;\n",
        "src/domain/order.ts": "import { dto } from '../api/dto';\nexport const Order = dto;\n",
        "src/api/dto.ts": "export const dto = 1;\n",
    }
    exit_code, report = run_pristine(files)
    assert exit_code == 1
    assert len(rule_findings(report, "DEP-6")) == 1


def test_allows_one_way_directory_dependencies(run_pristine: RunPristine) -> None:
    files = {
        "pkg/__init__.py": "",
        "pkg/api/__init__.py": "",
        "pkg/api/routes.py": "from pkg.services.orders import create_order\ndef post() -> int:\n    return create_order()\n",
        "pkg/services/__init__.py": "",
        "pkg/services/orders.py": "from pkg.domain.order import ORDER_ID\ndef create_order() -> int:\n    return ORDER_ID\n",
        "pkg/domain/__init__.py": "",
        "pkg/domain/order.py": "ORDER_ID = 1\n",
    }
    exit_code, report = run_pristine(files)
    assert exit_code == 0
    assert rule_findings(report, "DEP-6") == []


def test_flags_bidirectional_parent_child_coupling_without_file_cycle(run_pristine: RunPristine) -> None:
    files = {
        "pkg/__init__.py": "",
        "pkg/app.py": "from pkg.sub.a import A\ndef run() -> int:\n    return A\n",
        "pkg/sub/__init__.py": "",
        "pkg/sub/a.py": "A = 1\n",
        "pkg/sub/b.py": "from pkg.app import run\ndef call() -> int:\n    return run()\n",
    }
    exit_code, report = run_pristine(files)
    assert exit_code == 1
    assert rule_findings(report, "DEP-3") == []
    assert len(rule_findings(report, "DEP-6")) == 1


def test_flags_bidirectional_parent_child_coupling_through_parent_chain(run_pristine: RunPristine) -> None:
    files = {
        "pkg/__init__.py": "",
        "pkg/app.py": "from pkg.sub.a import A\ndef run() -> int:\n    return A\n",
        "pkg/helper.py": "from pkg.app import run\ndef call() -> int:\n    return run()\n",
        "pkg/sub/__init__.py": "",
        "pkg/sub/a.py": "A = 1\n",
        "pkg/sub/b.py": "from pkg.helper import call\ndef trigger() -> int:\n    return call()\n",
    }
    exit_code, report = run_pristine(files)
    assert exit_code == 1
    assert rule_findings(report, "DEP-3") == []
    assert len(rule_findings(report, "DEP-6")) == 1


def test_allows_one_way_parent_child_barrels_and_facade_diamonds(run_pristine: RunPristine) -> None:
    files = {
        "pkg/__init__.py": "from pkg.sub.worker import work\n__all__ = ['work']\n",
        "pkg/types.py": "VALUE = 1\n",
        "pkg/facade.py": (
            "from pkg.sub.worker import work\n"
            "from pkg.types import VALUE\n"
            "def run() -> int:\n"
            "    return work() + VALUE\n"
        ),
        "pkg/sub/__init__.py": "",
        "pkg/sub/worker.py": "from pkg.types import VALUE\ndef work() -> int:\n    return VALUE\n",
    }
    exit_code, report = run_pristine(files)
    assert exit_code == 0
    assert rule_findings(report, "DEP-6") == []


def _init_repo_files(repo: Path, files: dict[str, str]) -> None:
    repo.mkdir(parents=True, exist_ok=True)
    run_git(repo, "init")
    for rel, content in files.items():
        target = repo / rel
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(content, encoding="utf-8")


def test_excludes_barrels_in_directory_cycles(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    repo = tmp_path / "repo"
    files = {
        "src/a/index.ts": "export { b } from '../b/mod';\n",
        "src/a/mod.ts": "export const a = 1;\n",
        "src/b/mod.ts": "import { a } from '../a/mod';\nexport const b = a;\n",
    }
    _init_repo_files(repo, files)
    monkeypatch.chdir(repo)
    assert check_directory_direction(sorted(files)) == []


def test_subset_scan_never_reports_unchecked_files_in_directory_cycles(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    cycle_repo = tmp_path / "cycle"
    cycle_files = {
        "src/a/unused.ts": "export const u = 1;\n",
        "src/a/link.ts": "import { b } from '../b/link';\nexport const a = b;\n",
        "src/b/link.ts": "import { a } from '../a/link';\nexport const b = a;\n",
    }
    _init_repo_files(cycle_repo, cycle_files)
    monkeypatch.chdir(cycle_repo)
    assert check_directory_direction(["src/a/unused.ts"]) == []
    findings = check_directory_direction(["src/b/link.ts"])
    assert [f.path for f in findings] == ["src/b/link.ts"]
