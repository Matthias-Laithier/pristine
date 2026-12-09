from pathlib import Path

import pytest

from pristine.checks.composition.architecture.fullstack_parity.check import check_fullstack_parity
from pristine.checks.composition.architecture.fullstack_parity.python_facts import analyze_python
from pristine.reports.findings import Finding


def _check_tree(tmp_path: Path, monkeypatch: pytest.MonkeyPatch, files: dict[str, str]) -> list[Finding]:
    tmp_path.mkdir(parents=True, exist_ok=True)
    monkeypatch.chdir(tmp_path)
    for rel, content in files.items():
        target = tmp_path / rel
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(content, encoding="utf-8")
    return check_fullstack_parity(sorted(files))


def test_empty_route_with_mounted_prefix_and_keyword_router_mount(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    files = {
        "backend/users.py": (
            "from fastapi import APIRouter\n"
            "router = APIRouter()\n"
            '@router.get("")\n'
            "def list_users() -> list[str]:\n    return []\n"
        ),
        "backend/main.py": (
            "from fastapi import FastAPI\n"
            "from backend.users import router\n"
            "app = FastAPI()\n"
            'app.include_router(router=router, prefix="/api/users")\n'
        ),
        "web/client.ts": 'export const load = () => fetch("/api/users");\n',
    }
    assert _check_tree(tmp_path, monkeypatch, files) == []


def test_multiple_routers_in_one_module_do_not_cross_contaminate_prefixes(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    routers_py = (
        "from fastapi import APIRouter\n"
        "pub_router = APIRouter()\nadm_router = APIRouter()\nroot_router = APIRouter()\n"
        '@pub_router.get("/items")\ndef pub_items() -> list[str]:\n    return []\n'
        '@adm_router.get("/items")\ndef adm_items() -> list[str]:\n    return []\n'
        '@root_router.get("/api/ping")\ndef ping() -> dict[str, str]:\n    return {}\n'
    )
    main_py = (
        "from fastapi import FastAPI\n"
        "from backend.routers import adm_router, pub_router, root_router\n"
        'app = FastAPI()\napp.include_router(pub_router, prefix="/api/pub")\n'
        'app.include_router(adm_router, prefix="/api/adm")\napp.include_router(root_router, prefix="")\n'
    )
    client_ts = (
        'export const a = () => fetch("/api/pub/items");\n'
        'export const b = () => fetch("/api/adm/items");\n'
        'export const c = () => fetch("/api/ping");\n'
    )
    files = {"backend/routers.py": routers_py, "backend/main.py": main_py, "web/client.ts": client_ts}
    assert _check_tree(tmp_path, monkeypatch, files) == []


def test_env_prefix_separates_base_settings_fields_and_deep_attr_chain_is_safe(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    files = {
        "backend/db_cfg.py": (
            "from pydantic_settings import BaseSettings, SettingsConfigDict\n"
            "class DbSettings(BaseSettings):\n"
            '    model_config = SettingsConfigDict(env_prefix="DB_")\n'
            '    host: str = "localhost"\n'
        ),
        "backend/redis_cfg.py": (
            "from pydantic_settings import BaseSettings\n"
            "class RedisSettings(BaseSettings):\n"
            "    class Config:\n"
            '        env_prefix = "REDIS_"\n'
            '    host: str = "localhost"\n'
        ),
    }
    assert _check_tree(tmp_path, monkeypatch, files) == []

    deep_code = "def f(obj: object) -> object:\n    return obj" + ".a" * 1200 + "()\n"
    assert analyze_python(deep_code) is not None
