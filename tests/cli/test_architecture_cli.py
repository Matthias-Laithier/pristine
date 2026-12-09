import argparse
import json
from pathlib import Path

import pytest

from pristine.contract.loading import load_contract
from tests.conftest import json_list, json_object, run_git
lazy from pristine.cli.architecture.atlas import run_map
lazy from pristine.cli.architecture.impact import run_impact
lazy from pristine.cli.architecture.init_contract import run_init

INIT_SAMPLE_FILES = {
    "src/api/routes.py": "from src.services.users import get_user\n",
    "src/services/users.py": "from src.domain.user import User\ndef get_user() -> type[User]:\n    return User\n",
    "src/domain/user.py": "from src.db.repo import STORE\nclass User:\n    store = STORE\n",
    "src/db/repo.py": "STORE = 1\n",
    "src/adapters/http.py": "URL = 'https://example.com'\n",
    "src/features/auth/login.py": "OK = True\n",
    "src/features/billing/invoice.py": "TOTAL = 0\n",
    "generated/schema.py": "AUTO = 1\n",
    "dist/bundle.js": "export const x = 1;\n",
}

MAP_SAMPLE_FILES = {
    "pristine.toml": 'layers = ["api", "services", "domain"]\n',
    "api/routes.py": "from services.user import load_user\nfrom domain.model import User\n",
    "services/user.py": "from domain.model import User\ndef load_user() -> type[User]:\n    return User\n",
    "domain/model.py": "class User:\n    pass\n",
    "alpha/one.py": "from beta.two import TWO\nONE = TWO\n",
    "beta/two.py": "from alpha.one import ONE\nTWO = ONE\n",
    "tests/test_model.py": "from domain.model import User\ndef test_u():\n    assert User is User\n",
}


def _write_tree(root: Path, files: dict[str, str]) -> None:
    for name, text in files.items():
        target = root / name
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(text, encoding="utf-8")


def _init_git_repo(root: Path, files: dict[str, str]) -> None:
    _write_tree(root, files)
    run_git(root, "init")
    run_git(root, "config", "user.email", "test@example.com")
    run_git(root, "config", "user.name", "Test User")
    run_git(root, "add", ".")
    run_git(root, "commit", "-m", "initial")


def _impact_args(
    paths: list[Path] | None = None,
    *,
    changed: bool = False,
    diff: str | None = None,
    tests_only: bool = False,
    as_json: bool = False,
    max_blast_radius: int | None = None,
) -> argparse.Namespace:
    return argparse.Namespace(
        paths=paths or [],
        changed=changed,
        diff=diff,
        tests_only=tests_only,
        json=as_json,
        max_blast_radius=max_blast_radius,
    )


def test_impact_transitive_blast_radius_and_threshold(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str]
) -> None:
    _init_git_repo(
        tmp_path,
        {
            "pkg/__init__.py": "",
            "pkg/core/base.py": "VALUE = 1\n",
            "pkg/services/worker.py": "from pkg.core.base import VALUE\nWORK = VALUE\n",
            "pkg/api/handler.py": "from pkg.services.worker import WORK\nOUT = WORK\n",
            "pkg/other/leaf.py": "ALONE = 2\n",
            "tests/test_handler.py": "from pkg.api.handler import OUT\ndef test_out():\n    assert OUT == 1\n",
        },
    )
    (tmp_path / "pkg/core/base.py").write_text("VALUE = 2\n", encoding="utf-8")
    monkeypatch.chdir(tmp_path)

    assert run_impact(_impact_args(changed=True, as_json=True)) == 0
    doc = json_object(json.loads(capsys.readouterr().out))
    assert doc["touched"] == ["pkg/core/base.py"]
    assert doc["direct_dependents"] == ["pkg/services/worker.py"]
    assert doc["transitive_dependents"] == ["pkg/api/handler.py", "pkg/services/worker.py"]
    assert doc["affected_features"] == ["pkg/api", "pkg/core", "pkg/services"]
    assert doc["affected_tests"] == ["tests/test_handler.py"]
    assert doc["blast_radius_pct"] == 40.0
    assert doc["global_impact"] is False

    assert run_impact(_impact_args(changed=True, max_blast_radius=30)) == 1
    assert "exceeds max 30%" in capsys.readouterr().out
    assert run_impact(_impact_args(changed=True, max_blast_radius=50)) == 0
    capsys.readouterr()


def test_impact_tests_only_global_impact_and_git_error(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str]
) -> None:
    _init_git_repo(
        tmp_path,
        {
            "pkg/core.py": "VALUE = 1\n",
            "tests/test_core.py": "from pkg.core import VALUE\ndef test_v():\n    assert VALUE == 1\n",
            "tests/test_direct.py": "def test_d():\n    assert 1 == 1\n",
            "pyproject.toml": "[project]\nname = 'demo'\n",
            "migrations/0001_init.sql": "CREATE TABLE items (id INT);\n",
        },
    )
    monkeypatch.chdir(tmp_path)

    assert run_impact(_impact_args([Path("pkg/core.py"), Path("tests/test_direct.py")], tests_only=True)) == 0
    assert capsys.readouterr().out.splitlines() == ["tests/test_core.py", "tests/test_direct.py"]

    assert run_impact(_impact_args([Path("pkg/core.py")], tests_only=True, as_json=True)) == 0
    assert json_list(json.loads(capsys.readouterr().out)) == ["tests/test_core.py"]

    assert run_impact(_impact_args([Path("pyproject.toml")], as_json=True)) == 0
    assert json_object(json.loads(capsys.readouterr().out))["global_impact"] is True

    assert run_impact(_impact_args([Path("migrations/0001_init.sql")], as_json=True)) == 0
    assert json_object(json.loads(capsys.readouterr().out))["global_impact"] is True

    assert run_impact(_impact_args(diff="nonexistent-ref-xyz")) == 3
    assert "could not resolve git changes" in capsys.readouterr().err


def test_map_layers_hubs_cycles_and_contract(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str]
) -> None:
    _write_tree(tmp_path, MAP_SAMPLE_FILES)
    monkeypatch.chdir(tmp_path)

    assert run_map(argparse.Namespace(path=Path("."), json=True)) == 0
    doc = json_object(json.loads(capsys.readouterr().out))
    assert [json_list(layer) for layer in json_list(doc["directory_layers"])] == [
        ["alpha", "api", "beta"],
        ["services"],
        ["domain"],
    ]
    assert [json_list(cycle) for cycle in json_list(doc["cycles"])] == [["alpha", "beta"]]
    assert json_object(json_list(doc["top_hubs"])[0]) == {
        "path": "domain/model.py",
        "in_degree": 2,
        "out_degree": 0,
    }
    counts = json_object(doc["counts"])
    assert (counts["production_files"], counts["test_files"]) == (5, 1)
    assert json_object(doc["contract"])["layers"] == ["api", "services", "domain"]

    assert run_map(argparse.Namespace(path=Path("."), json=False)) == 0
    text = capsys.readouterr().out
    assert "Directory layers (top -> down):" in text
    assert "domain/model.py (in: 2, out: 0)" in text
    assert "alpha <-> beta" in text


def test_init_preview_and_write_parseable_contract(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str]
) -> None:
    _write_tree(tmp_path, INIT_SAMPLE_FILES)
    monkeypatch.chdir(tmp_path)

    assert run_init(argparse.Namespace(path=Path("."), write=False, force=False)) == 0
    preview = capsys.readouterr().out
    assert 'layers = ["api", "services", "domain", "db"]' in preview
    assert 'service_dirs = ["adapters", "services"]' in preview
    assert 'isolated = ["src/features/*"]' in preview
    assert 'exclude = ["generated/**", "dist/**"]' in preview
    assert not (tmp_path / "pristine.toml").exists()

    assert run_init(argparse.Namespace(path=Path("."), write=True, force=False)) == 0
    capsys.readouterr()
    contract = load_contract(tmp_path)
    assert contract.layers == ("api", "services", "domain", "db")
    assert contract.service_dirs == ("adapters", "services")
    assert contract.isolated == ("src/features/*",)
    assert contract.exclude == ("generated/**", "dist/**")


def test_init_refuses_overwrite_without_force_and_allows_force(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str]
) -> None:
    _write_tree(tmp_path, {**INIT_SAMPLE_FILES, "pristine.toml": 'layers = ["custom"]\n'})
    monkeypatch.chdir(tmp_path)

    assert run_init(argparse.Namespace(path=Path("."), write=True, force=False)) == 2
    assert "already exists" in capsys.readouterr().err
    assert load_contract(tmp_path).layers == ("custom",)

    assert run_init(argparse.Namespace(path=Path("."), write=True, force=True)) == 0
    capsys.readouterr()
    assert load_contract(tmp_path).layers == ("api", "services", "domain", "db")
