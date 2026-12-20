use crate::checks::composition::architecture_b::tests::support::{
    RepoCase, Severity, cases, check_repo_cases, fixtures, repo, run_dep14 as run,
};

static CLIENT_CASES: &[RepoCase<'static>] = cases![
    "dep14-clients" => (fixtures![
            "backend/app.py" => "from fastapi import FastAPI\napp = FastAPI()\n@app.get(\"/api/users\")\ndef users():\n    return []\n",
            "web/client.ts" => concat!(
                "import axios from \"axios\";\n",
                "export const bad = () => axios.get(\"/api/missing\");\n",
                "export const worse = () => ky.post(\"/api/also-missing\");\n"
            ),
        ],
        &[
            ("web/client.ts", 2, Severity::Warning),
            ("web/client.ts", 3, Severity::Warning),
        ],
    ),
    "dep14-mounts" => (fixtures![
            "backend/routers.py" => concat!(
                "from fastapi import APIRouter\npub_router = APIRouter()\nadm_router = APIRouter()\nroot_router = APIRouter()\n",
                "@pub_router.get(\"/items\")\ndef pub_items() -> list[str]:\n    return []\n",
                "@adm_router.get(\"/items\")\ndef adm_items() -> list[str]:\n    return []\n",
                "@root_router.get(\"/api/ping\")\ndef ping() -> dict[str, str]:\n    return {}\n"
            ),
            "backend/main.py" => concat!(
                "from fastapi import FastAPI\n",
                "from backend.routers import adm_router, pub_router, root_router\napp = FastAPI()\n",
                "app.include_router(pub_router, prefix=\"/api/pub\")\n",
                "app.include_router(adm_router, prefix=\"/api/adm\")\n",
                "app.include_router(root_router, prefix=\"\")\n"
            ),
            "web/client.ts" => concat!(
                "export const a = () => fetch(\"/api/pub/items\");\n",
                "export const b = () => fetch(\"/api/adm/items\");\n",
                "export const c = () => fetch(\"/api/ping\");\n"
            ),
        ],
        &[],
    ),
    "dep14-settings" => (fixtures![
            "app/config_a.py" => concat!(
                "from typing import ClassVar\nfrom pydantic_settings import BaseSettings, SettingsConfigDict\n",
                "class SettingsA(BaseSettings):\n",
                "    model_config: SettingsConfigDict = SettingsConfigDict()\n",
                "    _internal: str = 'x'\n    SHARED_CONST: ClassVar[str] = 'v'\n",
                "    database_url: str = 'sqlite://'\n"
            ),
            "app/config_b.py" => concat!(
                "from typing import ClassVar\nfrom pydantic_settings import BaseSettings, SettingsConfigDict\n",
                "class SettingsB(BaseSettings):\n",
                "    model_config: SettingsConfigDict = SettingsConfigDict()\n",
                "    _internal: str = 'x'\n    SHARED_CONST: ClassVar[str] = 'v'\n",
                "    DATABASE_URL: str = 'sqlite://'\n"
            ),
        ],
        &[
            ("app/config_a.py", 7, Severity::Warning),
            ("app/config_b.py", 7, Severity::Warning),
        ],
    ),
    "dep14-prefixes" => (fixtures![
            "backend/db_cfg.py" => concat!(
                "from pydantic_settings import BaseSettings, SettingsConfigDict\n",
                "class DbSettings(BaseSettings):\n",
                "    model_config = SettingsConfigDict(env_prefix=\"DB_\")\n",
                "    host: str = \"localhost\"\n"
            ),
            "backend/redis_cfg.py" => concat!(
                "from pydantic_settings import BaseSettings\nclass RedisSettings(BaseSettings):\n",
                "    class Config:\n        env_prefix = \"REDIS_\"\n    host: str = \"localhost\"\n"
            ),
        ],
        &[],
    ),
];

static ROUTE_CASES: &[RepoCase<'static>] = cases![
    "dep14-unregistered" => (fixtures![
        "backend/__init__.py" => "",
        "backend/routes/__init__.py" => "from backend.routes.users import router as users_router\n",
        "backend/routes/users.py" => concat!(
            "from fastapi import APIRouter\nrouter = APIRouter()\n",
            "@router.get(\"/api/users\")\ndef list_users() -> list[str]:\n    return []\n"
        ),
        "backend/routes/orphan.py" => concat!(
            "from fastapi import APIRouter\norphan_router = APIRouter()\n",
            "@orphan_router.post(\"/api/orphan\")\n",
            "def create_orphan() -> dict[str, str]:\n    return {}\n"
        ),
        "backend/main.py" => concat!(
            "from fastapi import FastAPI\nfrom backend.routes import users_router\n",
            "app = FastAPI()\napp.include_router(users_router)\n"
        ),
    ], &[("backend/routes/orphan.py", 2, Severity::Error)]),
    "dep14-routes" => (fixtures![
        "backend/users_a.py" => concat!(
            "from fastapi import APIRouter\nrouter = APIRouter(prefix=\"/api/users\")\n",
            "@router.get(\"/{user_id}\")\ndef get_a() -> dict[str, str]:\n    return {}\n"
        ),
        "backend/users_b.py" => concat!(
            "from fastapi import FastAPI\nfrom backend.users_a import router\napp = FastAPI()\n",
            "app.include_router(router)\n",
            "@app.get(\"/api/users/{id:int}\")\ndef get_b() -> dict[str, str]:\n    return {}\n",
            "@app.post(\"/api/users/{id:int}\")\ndef post_b() -> dict[str, str]:\n    return {}\n"
        ),
    ], &[
        ("backend/users_a.py", 3, Severity::Error),
        ("backend/users_b.py", 5, Severity::Error),
    ]),
    "dep14-fetch" => (fixtures![
        "backend/users.py" => concat!(
            "from fastapi import APIRouter\nrouter = APIRouter()\n",
            "@router.get(\"/users/{user_id}\")\ndef get_user() -> dict[str, str]:\n    return {}\n"
        ),
        "backend/main.py" => concat!(
            "from fastapi import FastAPI\nfrom backend.users import router\napp = FastAPI()\n",
            "app.include_router(router, prefix=\"/api\")\n"
        ),
        "web/client.ts" => concat!(
            "export const ok = (id: string) => fetch(`/api/users/${id}?full=1`);\n",
            "export const bad = () => fetch(\"/api/orders\");\n",
            "export const dyn = (res: string) => fetch(`/api/${res}`);\n"
        ),
    ], &[("web/client.ts", 2, Severity::Warning)]),
    "dep14-empty-route" => (fixtures![
        "backend/users.py" => concat!(
            "from fastapi import APIRouter\nrouter = APIRouter()\n",
            "@router.get(\"\")\ndef list_users() -> list[str]:\n    return []\n"
        ),
        "backend/main.py" => concat!(
            "from fastapi import FastAPI\nfrom backend.users import router\napp = FastAPI()\n",
            "app.include_router(router=router, prefix=\"/api/users\")\n"
        ),
        "web/client.ts" => "export const load = () => fetch(\"/api/users\");\n",
    ], &[]),
    "dep14-monorepo" => (fixtures![
        "apps/a/pyproject.toml" => "[project]\nname = \"a\"\n",
        "apps/a/src/settings.py" => "from pydantic_settings import BaseSettings\nclass S(BaseSettings):\n    port: int = 8000\n",
        "apps/a/src/routers/api/v1/items/route.py" => concat!(
            "from fastapi import APIRouter\nrouter = APIRouter()\n",
            "@router.get(\"/{item_id}\")\ndef get_item(item_id: str) -> dict[str, str]:\n    return {}\n"
        ),
        "apps/a/src/routers/api/v1/orders/route.py" => concat!(
            "from fastapi import APIRouter\nrouter = APIRouter()\n",
            "@router.get(\"/{order_id}\")\ndef get_order(order_id: str) -> dict[str, str]:\n    return {}\n"
        ),
        "apps/b/pyproject.toml" => "[project]\nname = \"b\"\n",
        "apps/b/src/settings.py" => "from pydantic_settings import BaseSettings\nclass S(BaseSettings):\n    port: int = 8001\n",
        "apps/b/src/main.py" => concat!(
            "from fastapi import APIRouter, FastAPI\napp = FastAPI()\nrouter = APIRouter(prefix='/v1')\n",
            "@router.post(\"/skills/match\")\ndef match() -> dict[str, str]:\n    return {}\n",
            "app.include_router(router)\n"
        ),
        "apps/web/src/client.ts" => "export const run = () => fetch('/api/skills/match');\n",
    ], &[]),
];

#[test]
fn clients_mounts_and_settings() {
    check_repo_cases(CLIENT_CASES, run);
}

#[test]
fn routes_fetches_and_monorepos() {
    check_repo_cases(ROUTE_CASES, run);
}

#[test]
fn route_messages() {
    let findings = |index: usize| {
        let case = &ROUTE_CASES[index];
        let repo = repo(case.0, case.1);
        run(&repo)
    };
    let unregistered = findings(0);
    assert!(unregistered[0].message.contains("APIRouter 'orphan_router'"));
    let duplicates = findings(1);
    assert!(
        duplicates
            .iter()
            .all(|finding| finding.message.contains("GET /api/users/{}"))
    );
    let fetch = findings(2);
    assert!(fetch[0].message.contains("/api/orders"));
}
