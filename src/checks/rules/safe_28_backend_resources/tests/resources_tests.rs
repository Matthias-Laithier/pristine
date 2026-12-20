use crate::checks::boundaries::backend::test_support::{Severity, lines, py, py_at};
use crate::checks::definitions::CheckLanguages;
use crate::checks::registry::file_checks;
use crate::checks::rules::safe_28_backend_resources::lifecycle::check_resource_lifecycle as run;

const LOOP_RESOURCES: &str = r#"import httpx
from openai import OpenAI
from pydantic_settings import BaseSettings
class AppSettings(BaseSettings):
    key: str = 'x'
async def run(items: list[str]) -> None:
    for item in items:
        client = httpx.AsyncClient()
        def deferred() -> object:
            return httpx.AsyncClient()
        factory = lambda: httpx.AsyncClient()
    while items:
        ai = OpenAI()
        cfg = AppSettings()
        break
def lifespan() -> object:
    return httpx.Client()
"#;

const ROUTE_RESOURCES: &str = r#"import boto3
import redis.asyncio as aioredis
from sqlalchemy import create_engine
from pydantic_settings import BaseSettings
class AppSettings(BaseSettings):
    dsn: str = 'db'
@app.get('/a')
async def get_a() -> object:
    return create_engine('<SECRET>://db')
@router.post('/b')
async def post_b() -> object:
    return aioredis.from_url('redis://cache')
@users_router.api_route('/c')
def route_c() -> tuple[object, object]:
    return boto3.client('s3'), AppSettings()
@router.get('/ok')
async def ok(client: object = Depends(get_client)) -> object:
    return client
"#;

const ROUTE_RESOURCES_SOURCE: &str =
    "import httpx\n@app.get('/x')\ndef x() -> object:\n    return httpx.AsyncClient()\n";

const ZERO_MAXSIZE: &str = r#"from functools import lru_cache
import httpx
from fastapi import Depends
from app.config import AppSettings
@lru_cache(maxsize=0)
def get_settings() -> AppSettings:
    return AppSettings()
@router.get('/health')
def health(s: AppSettings = Depends(dependency=get_settings), client=httpx.Client()) -> str:
    return s.env
"#;

const SETTINGS_PROVIDERS: &str = r#"import functools
from functools import cache, lru_cache
from pydantic_settings import BaseSettings
class AppSettings(BaseSettings):
    env: str = 'dev'
def get_settings() -> AppSettings:
    return AppSettings()
def build_settings() -> AppSettings:
    cfg = AppSettings()
    return cfg
@lru_cache
def cached_a() -> AppSettings:
    return AppSettings()
@functools.lru_cache(maxsize=1)
def cached_b() -> AppSettings:
    return AppSettings()
@cache
def cached_c() -> AppSettings:
    return AppSettings()
@functools.cache
def cached_d() -> AppSettings:
    return AppSettings()
def bootstrap() -> str:
    settings = AppSettings()
    return settings.env
"#;

const PROVIDER_WITH_DEPENDS: &str = r#"from fastapi import Depends
from app.config import AppSettings
def get_settings() -> AppSettings:
    return AppSettings()
@router.get('/health')
def health(s: AppSettings = Depends(get_settings)) -> str:
    return s.env
"#;

const PROVIDER_WITH_ROUTE_CALL: &str = r#"from .settings import AppSettings
def load_settings() -> AppSettings:
    return AppSettings()
@app.get('/info')
def info() -> str:
    return load_settings().env
"#;

const PROVIDER_STANDALONE: &str =
    "from app.config import AppSettings\ndef get_settings() -> AppSettings:\n    return AppSettings()\n";

#[test]
fn exports_all_backend_checks_in_id_order() {
    let checks: Vec<_> = file_checks()
        .iter()
        .copied()
        .filter(|check| {
            matches!(
                check.check_id,
                "SAFE-28" | "SAFE-29" | "SAFE-30" | "SAFE-31" | "SAFE-32" | "SAFE-33"
            )
        })
        .collect();
    let ids: Vec<_> = checks.iter().map(|check| check.check_id).collect();
    assert_eq!(ids, ["SAFE-28", "SAFE-29", "SAFE-30", "SAFE-31", "SAFE-32", "SAFE-33"]);
    assert_eq!(checks[0].languages, CheckLanguages::PythonAndRust);
    assert_eq!(checks[1].languages, CheckLanguages::PythonAndRust);
    assert_eq!(checks[4].languages, CheckLanguages::All);
    assert!(
        checks
            .iter()
            .enumerate()
            .all(|(index, check)| matches!(index, 0 | 1 | 4) || check.languages == CheckLanguages::PythonOnly)
    );
}

#[test]
fn safe_28_flags_loop_resources_and_stops_at_nested_scopes() {
    let findings = py(run, LOOP_RESOURCES);
    assert_eq!(lines(&findings), [8, 13, 14]);
    assert!(findings.iter().all(|finding| {
        finding.check_id == "SAFE-28"
            && finding.severity == Severity::Error
            && finding.message.contains("inside a loop")
    }));
}
#[test]
fn safe_28_flags_route_resources_with_qualified_aliases() {
    let findings = py(run, ROUTE_RESOURCES);
    assert_eq!(lines(&findings), [9, 12, 15, 15]);
    assert!(
        findings
            .iter()
            .all(|finding| finding.message.contains("route handler") && finding.message.contains("Depends"))
    );
}
#[test]
fn safe_28_exemptions_and_zero_maxsize_match_python() {
    for path in ["tests/test_api.py", "scripts/smoke.py", "app/__main__.py"] {
        assert!(py_at(run, path, ROUTE_RESOURCES_SOURCE).is_empty(), "{path}");
    }
    assert_eq!(lines(&py(run, ZERO_MAXSIZE)), [6]);
}

#[test]
fn safe_28_flags_only_uncached_settings_providers() {
    let findings = py_at(run, "app/config.py", SETTINGS_PROVIDERS);
    assert_eq!(lines(&findings), [6, 8]);
    assert!(
        findings
            .iter()
            .all(|finding| finding.message.contains("@lru_cache") && finding.message.contains(".env"))
    );
    let with_depends = py(run, PROVIDER_WITH_DEPENDS);
    assert_eq!(lines(&with_depends), [3]);
    let with_route_call = py(run, PROVIDER_WITH_ROUTE_CALL);
    assert_eq!(lines(&with_route_call), [2]);
    assert!(py(run, PROVIDER_STANDALONE).is_empty());
}
