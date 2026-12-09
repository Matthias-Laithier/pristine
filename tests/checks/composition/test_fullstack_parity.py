from pathlib import Path

import pytest

from pristine.checks.composition.architecture.fullstack_parity.check import CHECK_ID, check_fullstack_parity
from pristine.reports.findings import Finding, Severity


def _check_tree(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, files: dict[str, str], subset: list[str] | None = None
) -> list[Finding]:
    tmp_path.mkdir(parents=True, exist_ok=True)
    monkeypatch.chdir(tmp_path)
    for rel, content in files.items():
        target = tmp_path / rel
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(content, encoding="utf-8")
    return check_fullstack_parity(sorted(files) if subset is None else subset)


def test_rule_a_flags_unregistered_api_router_and_allows_registered_and_barrel(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    files = {
        "backend/__init__.py": "",
        "backend/routes/__init__.py": "from backend.routes.users import router as users_router\n",
        "backend/routes/users.py": (
            'from fastapi import APIRouter\nrouter = APIRouter()\n@router.get("/api/users")\n'
            "def list_users() -> list[str]:\n    return []\n"
        ),
        "backend/routes/orphan.py": (
            'from fastapi import APIRouter\norphan_router = APIRouter()\n@orphan_router.post("/api/orphan")\n'
            "def create_orphan() -> dict[str, str]:\n    return {}\n"
        ),
        "backend/self_reg.py": (
            "from fastapi import APIRouter, FastAPI\napp = FastAPI()\nlocal_router = APIRouter()\n"
            '@local_router.get("/api/health")\ndef health() -> dict[str, str]:\n    return {}\n'
            "app.include_router(local_router)\n"
        ),
        "backend/main.py": (
            "from fastapi import FastAPI\nfrom backend.routes import users_router\n"
            "app = FastAPI()\napp.include_router(users_router)\n"
        ),
    }
    findings = _check_tree(tmp_path, monkeypatch, files)
    assert [(f.path, f.line, f.check_id, f.severity) for f in findings] == [
        ("backend/routes/orphan.py", 2, CHECK_ID, Severity.ERROR)
    ]
    assert "APIRouter 'orphan_router'" in findings[0].message


def test_rule_b_flags_duplicate_routes_with_param_and_prefix_normalization(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    files = {
        "backend/users_a.py": (
            "from fastapi import APIRouter\n"
            'router = APIRouter(prefix="/api/users")\n'
            '@router.get("/{user_id}")\n'
            "def get_a() -> dict[str, str]:\n"
            "    return {}\n"
        ),
        "backend/users_b.py": (
            "from fastapi import FastAPI\n"
            "from backend.users_a import router\n"
            "app = FastAPI()\n"
            "app.include_router(router)\n"
            '@app.get("/api/users/{id:int}")\n'
            "def get_b() -> dict[str, str]:\n"
            "    return {}\n"
            '@app.post("/api/users/{id:int}")\n'
            "def post_b() -> dict[str, str]:\n"
            "    return {}\n"
        ),
    }
    findings = _check_tree(tmp_path, monkeypatch, files)
    assert [(f.path, f.line, f.severity) for f in findings] == [
        ("backend/users_a.py", 3, Severity.ERROR),
        ("backend/users_b.py", 5, Severity.ERROR),
    ]
    assert all("GET /api/users/{}" in f.message for f in findings)


def test_rule_c_flags_frontend_fetch_mismatch_and_handles_prefixes_and_templates(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    files = {
        "backend/users.py": (
            "from fastapi import APIRouter\n"
            "router = APIRouter()\n"
            '@router.get("/users/{user_id}")\n'
            "def get_user() -> dict[str, str]:\n"
            "    return {}\n"
        ),
        "backend/main.py": (
            "from fastapi import FastAPI\n"
            "from backend.users import router\n"
            "app = FastAPI()\n"
            'app.include_router(router, prefix="/api")\n'
        ),
        "web/client.ts": (
            "export const ok = (id: string) => fetch(`/api/users/${id}?full=1`);\n"
            'export const bad = () => fetch("/api/orders");\n'
            "export const dyn = (res: string) => fetch(`/api/${res}`);\n"
        ),
    }
    findings = _check_tree(tmp_path / "full", monkeypatch, files)
    assert [(f.path, f.line, f.severity) for f in findings] == [("web/client.ts", 2, Severity.WARNING)]
    assert "/api/orders" in findings[0].message

    frontend_only = {"web/client.ts": 'export const x = () => fetch("/api/orders");\n'}
    assert _check_tree(tmp_path / "fe_only", monkeypatch, frontend_only) == []


def test_rule_d_flags_duplicate_base_settings_fields_across_files(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    tpl = (
        "from typing import ClassVar\nfrom pydantic_settings import BaseSettings, SettingsConfigDict\n"
        "class {cls}(BaseSettings):\n    model_config: SettingsConfigDict = SettingsConfigDict()\n"
        "    _internal: str = 'x'\n    SHARED_CONST: ClassVar[str] = 'v'\n    {field}: str = 'sqlite://'\n"
    )
    files = {
        "app/config_a.py": tpl.format(cls="SettingsA", field="database_url") + "    only_a: str = 'a'\n",
        "app/config_b.py": tpl.format(cls="SettingsB", field="DATABASE_URL") + "    only_b: str = 'b'\n",
        "tests/test_settings.py": (
            "from pydantic_settings import BaseSettings\nclass TestSettings(BaseSettings):\n    only_a: str = 't'\n"
        ),
    }
    findings = _check_tree(tmp_path, monkeypatch, files)
    assert [(f.path, f.line, f.severity) for f in findings] == [
        ("app/config_a.py", 7, Severity.WARNING),
        ("app/config_b.py", 7, Severity.WARNING),
    ]
    assert "app/config_b.py" in findings[0].message
    assert "app/config_a.py" in findings[1].message


def test_monorepo_scoping_proxy_api_prefix_and_file_based_routers(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    files = {
        "apps/a/pyproject.toml": '[project]\nname = "a"\n',
        "apps/a/src/settings.py": "from pydantic_settings import BaseSettings\nclass S(BaseSettings):\n    port: int = 8000\n",
        "apps/a/src/routers/api/v1/items/route.py": (
            'from fastapi import APIRouter\nrouter = APIRouter()\n@router.get("/{item_id}")\n'
            "def get_item(item_id: str) -> dict[str, str]:\n    return {}\n"
        ),
        "apps/a/src/routers/api/v1/orders/route.py": (
            'from fastapi import APIRouter\nrouter = APIRouter()\n@router.get("/{order_id}")\n'
            "def get_order(order_id: str) -> dict[str, str]:\n    return {}\n"
        ),
        "apps/b/pyproject.toml": '[project]\nname = "b"\n',
        "apps/b/src/settings.py": "from pydantic_settings import BaseSettings\nclass S(BaseSettings):\n    port: int = 8001\n",
        "apps/b/src/main.py": (
            "from fastapi import APIRouter, FastAPI\napp = FastAPI()\nrouter = APIRouter(prefix='/v1')\n"
            '@router.post("/skills/match")\ndef match() -> dict[str, str]:\n    return {}\n'
            "app.include_router(router)\n"
        ),
        "apps/web/src/client.ts": "export const run = () => fetch('/api/skills/match');\n",
    }
    assert _check_tree(tmp_path, monkeypatch, files) == []
